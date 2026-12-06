use std::any::Any;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, Weak};

use laravel::container::{Container, Registrar};
use laravel::context::Context;
use laravel::foundation::ServiceProvider;
use laravel::view::Engine;

use crate::{fail, nested::RegisteredBlade};

type Service = Arc<dyn Any + Send + Sync>;
type ServiceMap = BTreeMap<&'static str, Service>;
type Resolve = for<'a> fn(
    &'a Container,
) -> Pin<Box<dyn Future<Output = laravel::Result<Service>> + Send + 'a>>;

/// The application's named, boot-resolved services for injection into views.
#[derive(Clone, Default)]
pub struct InjectedServices(Arc<OnceLock<ServiceMap>>);

impl InjectedServices {
    /// Retrieves a service by its registered name and Rust type.
    pub fn get<T: Send + Sync + 'static>(&self, name: &str) -> laravel::Result<Arc<T>> {
        let services = self
            .0
            .get()
            .ok_or_else(|| fail("view services have not booted"))?;
        let service = services
            .get(name)
            .ok_or_else(|| fail(format!("unknown view service '{name}'")))?;
        Arc::clone(service)
            .downcast()
            .map_err(|_| fail(format!("view service '{name}' has a different type")))
    }
}

/// Registers a Blade engine and makes boot-resolved services available to it.
///
/// Register this provider after MiniJinja so extensionless views prefer Blade.
/// A [`crate::BladeEngine`] also receives [package registrations](crate::register_blade_extensions)
/// at boot.
pub struct BladeServiceProvider<F> {
    build_engine: F,
    services: BTreeMap<&'static str, Resolve>,
    injected: InjectedServices,
    blade: OnceLock<BladeRegistration>,
}

struct BladeRegistration {
    engine: Arc<crate::BladeEngine>,
    slot: Weak<RegisteredBlade>,
}

impl<F, E> BladeServiceProvider<F>
where
    F: Fn(InjectedServices) -> E,
    E: Engine,
{
    /// Creates a provider with a factory for the framework view engine.
    pub fn new(build_engine: F) -> Self {
        Self {
            build_engine,
            services: BTreeMap::new(),
            injected: InjectedServices::default(),
            blade: OnceLock::new(),
        }
    }

    /// Resolves an application service at boot and exposes it under the given template name.
    ///
    /// Register the service in the application container, for example with `app.instance`.
    pub fn inject<T: Send + Sync + 'static>(mut self, name: &'static str) -> Self {
        self.services.insert(name, |app| {
            Box::pin(async move {
                let service: Service = app.resolve::<T>().await?;
                Ok(service)
            })
        });
        self
    }
}

impl<F, E> ServiceProvider for BladeServiceProvider<F>
where
    F: Fn(InjectedServices) -> E + Send + Sync + 'static,
    E: Engine,
{
    fn register(&self, app: &mut Registrar) {
        let engine = Arc::new((self.build_engine)(self.injected.clone()));
        let settings: Arc<dyn Any + Send + Sync> = engine.clone();
        let blade = settings.downcast::<crate::BladeEngine>().ok();
        if let Some(blade) = blade {
            let _ = blade.registered.set(Arc::downgrade(&blade));
            app.views()
                .namespace("pagination", "resources/views/vendor/pagination");
            #[cfg(feature = "mail")]
            app.views().namespace("mail", "resources/views/vendor/mail");
            for (namespace, directory) in &blade.namespaces {
                app.views().namespace(namespace, directory.clone());
            }
            for (index, directory) in blade.locations.iter().enumerate() {
                app.views()
                    .namespace(&crate::finder::location_namespace(index), directory.clone());
            }
            // These aliases let blade:cache dispatch views that have no framework entry point.
            for (index, directory) in blade.prepended_locations.iter().enumerate() {
                app.views().namespace(
                    &crate::finder::prepended_namespace(index),
                    directory.clone(),
                );
            }
            app.commands().add::<crate::commands::CheckCommand>();
            app.commands().add::<crate::commands::CacheCommand>();
            let registered = Arc::new(RegisteredBlade::new(Arc::clone(&blade)));
            app.instance(crate::commands::CommandEngine(Arc::clone(&blade)));
            let _ = self.blade.set(BladeRegistration {
                engine: blade,
                slot: Arc::downgrade(&registered),
            });
            if let Some(namespace) = crate::warming::namespace() {
                app.views().namespace(namespace, crate::warming::SOURCE);
            }
            app.views().engine("blade.html", registered);
        } else {
            app.views().engine("blade.html", engine);
        }
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let mut services = ServiceMap::new();
        for (&name, resolve) in &self.services {
            services.insert(name, resolve(app).await?);
        }
        self.injected
            .0
            .set(services)
            .map_err(|_| fail("view services already booted"))?;
        if let Some(blade) = self.blade.get() {
            blade.engine.boot_packages(app.config())?;
            if Context::current().is_some() {
                let config = laravel::config();
                if std::ptr::eq(config.as_ref(), app.config()) {
                    RegisteredBlade::record(&config, &blade.slot);
                }
            }
        }
        Ok(())
    }
}
