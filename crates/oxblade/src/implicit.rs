//! Names supplied by Blade rather than by a template expression.

use crate::ast::DirectiveName;

macro_rules! names {
    (globals { $($global:ident = $name:literal),+ $(,)? }
     scoped { $($local:ident = $binding:literal),+ $(,)? }) => {
        $(pub(crate) const $global: &str = $name;)+
        $(pub(crate) const $local: &str = $binding;)+

        /// Fixed implicit names, including bindings supplied only by Laravel's PHP compiler.
        pub const FIXED: &[&str] = &[$($global),+];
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
