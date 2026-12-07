//! View variables supplied by Blade or its framework adapter.

use crate::{
    ast::DirectiveName,
    value::{Value, ValueMap},
};

macro_rules! names {
    (globals { $($global:ident = $name:literal),+ $(,)? }
     scoped { $($local:ident = $binding:literal),+ $(,)? }
     adapter { $($(#[$doc:meta])* $variant:ident = $injected:literal),+ $(,)? }) => {
        $(pub(crate) const $global: &str = $name;)+
        $(pub(crate) const $local: &str = $binding;)+

        /// A view variable injected by the Laravel adapter.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[non_exhaustive]
        pub enum AdapterVariable {
            $($(#[$doc])* $variant,)+
        }

        impl AdapterVariable {
            /// The variable name in the template, without a leading dollar sign.
            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $injected,)+ }
            }

            /// Add one registered adapter variable to the view data.
            pub fn bind<'a>(self, data: &mut ValueMap<'a>, value: Value<'a>) {
                data.insert(self.name().to_owned(), value);
            }

            /// Create a layer containing only registered adapter variables.
            pub fn layer<'a>(bindings: impl IntoIterator<Item = (Self, Value<'a>)>) -> ValueMap<'a> {
                bindings
                    .into_iter()
                    .map(|(binding, value)| (binding.name().to_owned(), value))
                    .collect()
            }
        }

        /// Fixed implicit names, including variables supplied by the adapter or PHP compiler.
        pub const FIXED: &[&str] = &[$($global,)+ $(AdapterVariable::$variant.name(),)+];
    };
}

names! {
    globals {
        LOOP = "loop",
        ERRORS = "errors",
        USER = "user",
        SLOT = "slot",
        ATTRIBUTES = "attributes",
        COMPONENT = "component",
        PHP_ENV = "__env",
        PHP_DATA = "__data",
        PHP_APP = "app",
        PHP_THIS = "this",
        PHP_GLOBALS = "GLOBALS",
    }
    scoped {
        AUTH_USER = "auth_user",
        ERROR_MESSAGE = "message",
        CONTEXT_VALUE = "value",
        EACH_KEY = "key",
    }
    adapter {
        /// The paginator made available to a pagination link view.
        Paginator = "paginator",
        /// The length-aware paginator's pagination window.
        Elements = "elements",
        /// The application name used by mail views.
        AppName = "app_name",
        /// The application URL used by mail views.
        AppUrl = "app_url",
        /// The application locale used by mail views.
        AppLocale = "app_locale",
        /// The year used by the mail footer.
        Year = "year",
    }
}

/// Names with a directive-dependent origin. `@each` supplies its key in the
/// child. Treat the key as reserved in session/context blocks as well.
pub fn directive_bindings(name: &str) -> &'static [&'static str] {
    use DirectiveName::*;
    match DirectiveName::builtin(name) {
        Some(Auth | Guest) => &[AUTH_USER],
        Some(Error) => &[ERROR_MESSAGE],
        Some(Session | Context) => &[CONTEXT_VALUE, EACH_KEY],
        Some(Each) => &[EACH_KEY],
        _ => &[],
    }
}
