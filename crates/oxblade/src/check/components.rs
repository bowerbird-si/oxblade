use std::collections::BTreeMap;

use crate::{
    engine::Environment as RenderEnvironment,
    loader::Loader,
    render::components::{ComponentRegistration, MethodCache, MethodRegistration},
    shape::{Direction, TypeDesc, TypeRegistry},
    value::Value,
};

use super::{Scope, Signature, types::shape_fields};

/// Static metadata for an effective class component registration.
#[derive(Clone, Debug)]
pub struct ClassComponentCheck {
    pub(super) tag: String,
    pub(super) view: Option<String>,
    pub(super) bindings_unknown: bool,
    pub(super) extra_view_data: bool,
    pub(super) input: TypeDesc,
    pub(super) projected: Scope,
    pub(super) methods: &'static [(&'static str, usize)],
}

impl ClassComponentCheck {
    /// The view known to the checker, if the component declares one.
    #[doc(hidden)]
    pub fn view(&self) -> Option<&str> {
        self.view.as_deref()
    }

    /// Shape accepted by the component's constructor.
    pub fn props(&self) -> &TypeDesc {
        &self.input
    }
}

/// Inventory entry for the `#[component]` macro. This is macro support, not a render hook.
#[doc(hidden)]
pub struct ComponentMetadata {
    /// The corresponding render registration.
    pub registration: ComponentRegistration,
    /// The named view of a component with no custom output hook.
    pub default_view: Option<&'static str>,
    /// Shape of the component's fields when exposed to a template.
    pub describe: fn(&mut TypeRegistry) -> TypeDesc,
    /// Rust lookup names and corresponding serialized names for projected fields.
    pub fields: &'static [(&'static str, &'static str)],
    /// Fields excluded from the template projection.
    pub except: &'static [&'static str],
    /// Names and exact arities of exposed methods, without extra type bounds.
    pub methods: &'static [(&'static str, usize)],
    /// Whether a custom hook supplies extra view data.
    pub extra_view_data: bool,
}

inventory::collect!(ComponentMetadata);

/// Inventory entry for `#[oxblade::methods]`. This is macro support, not a render hook.
#[doc(hidden)]
pub struct MethodMetadata {
    /// Qualified receiver type name matching [`MethodRegistration::type_name`].
    pub type_name: fn() -> &'static str,
    /// Dispatcher function pointer matching [`MethodRegistration::invoke`].
    pub invoke: for<'a> fn(
        &MethodCache<'a>,
        &Value<'a>,
        &str,
        &[Value<'a>],
    ) -> crate::error::Result<Value<'a>>,
    /// Builds static checker signatures and registers referenced shapes in `TypeRegistry`.
    pub signatures: fn(&mut TypeRegistry) -> Vec<(&'static str, Signature)>,
}

inventory::collect!(MethodMetadata);

pub(super) fn method_metadata(
    registration: &MethodRegistration,
) -> Option<&'static MethodMetadata> {
    let target_name = (registration.type_name)();
    inventory::iter::<MethodMetadata>.into_iter().find(|meta| {
        (meta.type_name)() == target_name && std::ptr::fn_addr_eq(meta.invoke, registration.invoke)
    })
}

impl<L: Loader> RenderEnvironment<L> {
    /// Describes the registered classes for the checker without invoking component hooks.
    pub fn class_component_checks(
        &self,
        types: &mut TypeRegistry,
    ) -> BTreeMap<String, ClassComponentCheck> {
        self.registered_components()
            .map(|(tag, registration)| {
                let input = (registration.fields)(types);
                let fallback = || {
                    let name = registration.name;
                    if name.contains("::") {
                        name.to_owned()
                    } else {
                        format!("components.{name}")
                    }
                };
                // Match the effective registration, not just its tag: a manual registration
                // can replace a macro-generated registration with the same name.
                let metadata = inventory::iter::<ComponentMetadata>
                    .into_iter()
                    .find(|meta| {
                        meta.registration.name == registration.name
                            && std::ptr::fn_addr_eq(
                                meta.registration.construct,
                                registration.construct,
                            )
                    });
                let (view, projected, methods, extra_view_data) = match metadata {
                    Some(meta) => {
                        let shape = (meta.describe)(types);
                        let fields = shape_fields(types, &shape, Direction::Serialize);
                        let projected = Scope::from(
                            meta.fields
                                .iter()
                                .filter(|(name, wire)| {
                                    !meta.except.contains(name) && !meta.except.contains(wire)
                                })
                                .map(|(name, wire)| {
                                    (
                                        (*name).into(),
                                        fields
                                            .bindings
                                            .get(*wire)
                                            .cloned()
                                            .unwrap_or(TypeDesc::Any),
                                    )
                                })
                                .collect::<BTreeMap<_, _>>(),
                        );
                        (
                            meta.default_view.map(str::to_owned),
                            projected,
                            meta.methods,
                            meta.extra_view_data,
                        )
                    }
                    None => (Some(fallback()), Scope::new(), &[][..], true),
                };
                (
                    tag.to_owned(),
                    ClassComponentCheck {
                        tag: tag.to_owned(),
                        view,
                        bindings_unknown: metadata.is_none(),
                        extra_view_data,
                        input,
                        projected,
                        methods,
                    },
                )
            })
            .collect()
    }

    /// Registers shapes referenced by registered `#[oxblade::methods]` parameter and return types.
    ///
    /// Call before constructing a [`super::Checker`] when templates chain fields or methods
    /// on types returned by registered receiver methods.
    pub fn register_method_types(&self, types: &mut TypeRegistry) {
        for registration in self.methods.iter() {
            if let Some(meta) = method_metadata(registration) {
                let _ = (meta.signatures)(types);
            }
        }
    }
}
