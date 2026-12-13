use std::sync::Arc;

use laravel::config::Config;
use oxblade::{
    engine::{Environment, EnvironmentBuilder},
    error::Result,
    loader::MemoryLoader,
};

/// The loader-independent builder a package uses to register Blade extensions.
///
/// The adapter takes registrations from this builder. The app supplies render options
/// through [`crate::BladeEngine`], and providers supply view paths through Laravel.
pub type BladeExtensions = EnvironmentBuilder<MemoryLoader>;

type Configure = Arc<dyn Fn(BladeExtensions, &Config) -> Result<BladeExtensions> + Send + Sync>;

#[derive(Clone)]
struct PackageExtensions(Vec<Configure>);

/// Adds Blade registrations from a package's [service provider configuration hook].
///
/// The callback receives the application's final configuration and runs once when
/// [`crate::BladeServiceProvider`] boots. Packages run in provider order, followed by
/// the application's [`crate::BladeEngine::extend`] and other registrations. The builder
/// registers extensions such as helpers, directives and components. View directories are
/// registered separately through Laravel's registrar.
///
/// ```
/// # #[cfg(feature = "check")]
/// # {
/// use laravel::config::Config;
/// use oxblade_laravel::register_blade_extensions;
///
/// let mut config = Config::default();
/// register_blade_extensions(&mut config, |builder, _config| {
///     builder.template_check(|_cx| {})
/// });
/// # }
/// ```
///
/// [service provider configuration hook]: laravel::foundation::ServiceProvider::config
pub fn register_blade_extensions(
    config: &mut Config,
    configure: impl Fn(BladeExtensions, &Config) -> BladeExtensions + Send + Sync + 'static,
) {
    try_register_blade_extensions(config, move |builder, config| {
        Ok(configure(builder, config))
    });
}

/// Adds fallible Blade registrations from a package's service provider configuration hook.
///
/// Callbacks run at boot in the same provider order as [`register_blade_extensions`].
/// A registration error stops boot and is reported to the application.
///
/// ```
/// use laravel::config::Config;
/// use oxblade_laravel::try_register_blade_extensions;
///
/// let mut config = Config::default();
/// try_register_blade_extensions(&mut config, |builder, _config| {
///     builder.tag_namespace("pkg", "pkg::")
/// });
/// ```
pub fn try_register_blade_extensions(
    config: &mut Config,
    configure: impl Fn(BladeExtensions, &Config) -> Result<BladeExtensions> + Send + Sync + 'static,
) {
    let configure = Arc::new(configure);
    if let Some(extensions) = config.get_mut::<PackageExtensions>() {
        extensions.0.push(configure);
    } else {
        config.set(PackageExtensions(vec![configure]));
    }
}

pub(crate) fn build(config: &Config) -> Result<Option<BladeExtensions>> {
    let Some(extensions) = config.get::<PackageExtensions>() else {
        return Ok(None);
    };
    let mut builder = Environment::builder(MemoryLoader::new()).condition_helper("feature")?;
    for configure in &extensions.0 {
        builder = configure(builder, config)?;
    }
    Ok(Some(builder))
}
