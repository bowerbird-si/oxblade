use crate::{
    engine::{Environment, EnvironmentBuilder},
    eval::Helper,
    extend::{DirectiveArgs, DirectiveContext, DirectiveOutput},
    loader::{Loader, component_views},
    render::components::ComponentRegistration,
    shape::TypeDesc,
};

use super::{Checker, Signature, TemplateCheck, TemplateCheckContext};

impl<L: Loader> EnvironmentBuilder<L> {
    /// Registers a static template check callback invoked by [`Checker`] and `blade:check`.
    ///
    /// Callbacks run in registration order once per checked template, after the built-in
    /// expression and directive checks. Packages using `oxblade-laravel` can register checks
    /// through `BladeExtensions` (`register_blade_extensions` / `try_register_blade_extensions`).
    pub fn template_check(
        mut self,
        check: impl Fn(&mut TemplateCheckContext<'_, '_>) + Send + Sync + 'static,
    ) -> Self {
        std::sync::Arc::make_mut(&mut self.0.extensions)
            .template_checks
            .push(std::sync::Arc::new(check));
        self
    }

    /// Registers a shared static template check callback invoked by [`Checker`] and `blade:check`.
    pub fn add_template_check(mut self, check: TemplateCheck) -> Self {
        std::sync::Arc::make_mut(&mut self.0.extensions)
            .template_checks
            .push(check);
        self
    }

    /// Registers a helper and the argument and return types used by the static checker.
    pub fn helper_with_signature(
        self,
        name: impl Into<String>,
        helper: Helper,
        signature: Signature,
    ) -> Self {
        let name = name.into();
        let mut builder = self.helper(&name, helper);
        std::sync::Arc::make_mut(&mut builder.0.extensions)
            .helper_signatures
            .insert(name, signature);
        builder
    }

    /// Registers a function directive and the argument types used by the static checker.
    ///
    /// The callback writes its output directly. The checker uses only the signature's parameters.
    /// Returns an error if the name is reserved as a block directive's closer.
    pub fn directive_fn_with_signature<F>(
        self,
        name: &str,
        callback: F,
        signature: Signature,
    ) -> crate::error::Result<Self>
    where
        F: for<'r, 'a> Fn(
                DirectiveArgs<'r, 'a>,
                &mut DirectiveOutput<'_>,
                &DirectiveContext<'r, 'a>,
            ) -> crate::error::Result<()>
            + Send
            + Sync
            + 'static,
    {
        let mut builder = self.directive_fn(name, callback)?;
        std::sync::Arc::make_mut(&mut builder.0.extensions)
            .directive_signatures
            .insert(name.to_owned(), signature);
        Ok(builder)
    }
}

impl<L: Loader> Environment<L> {
    /// Whether debug directives execute during a render.
    pub fn debug_directives_enabled(&self) -> bool {
        self.debug_directives
    }

    /// Whether a helper has been registered explicitly.
    pub fn has_registered_helper(&self, name: &str) -> bool {
        self.helpers.contains_key(name)
    }

    /// Whether a custom directive dispatches to a function callback.
    pub fn has_function_directive(&self, name: &str) -> bool {
        self.extensions.function_directives.contains_key(name)
    }

    /// Returns the declared signature of a registered function directive.
    pub fn function_directive_signature(&self, name: &str) -> Option<&Signature> {
        self.extensions.directive_signatures.get(name)
    }

    /// Returns the opener parser for a registered closure directive, if `name` is one.
    pub fn closure_parser(&self, name: &str) -> Option<&crate::closures::ClosureParser> {
        self.directives.closure_parsers().get(name)
    }

    /// Returns the view that a registered include directive targets.
    pub fn registered_include_alias(&self, name: &str) -> Option<&str> {
        self.aliases.get(name).map(String::as_str)
    }

    /// Iterates over effective class registrations, keyed by their full tag names.
    pub fn registered_components(&self) -> impl Iterator<Item = (&str, ComponentRegistration)> {
        self.components
            .iter()
            .map(|(name, class)| (name.as_str(), class.registration))
    }

    /// Returns the exact class or view name an alias targets.
    pub fn registered_component_alias(&self, name: &str) -> Option<&str> {
        self.component_aliases.get(name).map(String::as_str)
    }

    /// Lists anonymous component candidates in resolution order before loader-specific fallback.
    pub fn anonymous_component_candidates(&self, name: &str) -> Vec<String> {
        let mut candidates = Vec::new();
        if let Some((namespace, local)) = name.split_once("::") {
            candidates.extend(component_views(&format!("{namespace}::components.{local}")));
            if let Some(directory) = self.anonymous_component_namespaces.get(namespace) {
                candidates.extend(component_views(local).into_iter().map(|view| {
                    let logical = view.strip_prefix("components.").unwrap_or(&view);
                    format!("{directory}.{logical}")
                }));
            }
        }
        candidates.extend(component_views(name));
        candidates
    }

    /// Adds the environment's registered helper and condition signatures to a checker.
    pub fn configure_checker(&self, checker: &mut Checker<'_>) {
        checker.helpers.extend(
            self.extensions
                .helper_signatures
                .iter()
                .map(|(name, signature)| (name.clone(), signature.clone())),
        );

        checker
            .conditions
            .extend(self.extensions.legacy_conditions.iter().filter_map(|name| {
                self.extensions
                    .helper_signatures
                    .get(name)
                    .map(|signature| (name.clone(), signature.clone()))
            }));

        checker
            .conditions
            .extend(
                self.extensions
                    .conditions
                    .iter()
                    .map(|(name, (_, parameters))| {
                        (
                            name.clone(),
                            Signature::new(parameters.clone(), TypeDesc::Bool),
                        )
                    }),
            );
        if !self.extensions.conditions.is_empty() || !self.extensions.legacy_conditions.is_empty() {
            checker.helpers.insert(
                "Blade::check".into(),
                Signature {
                    parameters: vec![TypeDesc::String],
                    variadic: Some(TypeDesc::Any),
                    returns: TypeDesc::Bool,
                },
            );
        }
        checker
            .methods
            .extend(
                self.extensions
                    .attribute_bag_methods
                    .iter()
                    .map(|(name, method)| {
                        (
                            (super::ATTRIBUTE_BAG_RECEIVER.to_owned(), name.clone()),
                            method.signature.clone(),
                        )
                    }),
            );
        checker
            .template_checks
            .extend(self.extensions.template_checks.iter().cloned());
        if !self.methods.is_empty() {
            let mut types = crate::shape::TypeRegistry::default();
            for registration in self.methods.iter() {
                let receiver = (registration.type_name)().to_owned();
                if let Some(meta) = super::components::method_metadata(registration) {
                    for (name, signature) in (meta.signatures)(&mut types) {
                        let key = (receiver.clone(), name.to_owned());
                        if let std::collections::btree_map::Entry::Vacant(slot) =
                            checker.methods.entry(key.clone())
                        {
                            slot.insert(signature);
                            checker.exact_arity_methods.insert(key);
                        }
                    }
                } else {
                    for &name in registration.names {
                        checker
                            .methods
                            .entry((receiver.clone(), name.to_owned()))
                            .or_insert_with(|| Signature {
                                parameters: Vec::new(),
                                variadic: Some(TypeDesc::Any),
                                returns: TypeDesc::Any,
                            });
                    }
                }
            }
        }
    }
}
