use std::{cell::RefCell, collections::BTreeMap};

use laravel::context::Context;
use laravel::url::RouteParam;
use serde_json::{Map, Value};

use crate::fail;

pub(crate) const ROUTE_ALIAS_KEY: &str = "__oxblade_route_alias";

/// Parameters passed to a route alias.
#[derive(Clone, Copy, Debug, Default)]
pub enum RouteArguments<'a> {
    /// No arguments.
    #[default]
    None,
    /// One value to fill the first placeholder.
    One(&'a Value),
    /// Values in the order of the route's placeholders.
    Positional(&'a [Value]),
    /// Placeholder values and extra query parameters by name.
    Named(&'a Map<String, Value>),
}

type BuildUrl = fn(RouteArguments<'_>) -> laravel::Result<String>;

#[cfg(feature = "route-named")]
type NamedRouter = dyn Fn(&str, RouteArguments<'_>) -> laravel::Result<String> + Send + Sync;

type RouteKeys = &'static [(&'static str, Option<&'static str>)];
type RouteMetadata = (&'static str, RouteKeys);

/// Typed framework route handlers indexed by their Blade aliases.
#[derive(Default)]
pub struct RouteAliases {
    aliases: BTreeMap<&'static str, BuildUrl>,
    pub(crate) metadata: BTreeMap<&'static str, RouteMetadata>,
    #[cfg(feature = "route-named")]
    named_router: Option<Box<NamedRouter>>,
}

impl RouteAliases {
    /// Creates an empty alias table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a URL generator under an alias, replacing any existing generator.
    ///
    /// The [`routes!`](crate::routes) macro creates these generators from handler functions.
    pub fn insert(&mut self, alias: &'static str, build: BuildUrl) {
        self.aliases.insert(alias, build);
    }

    /// Records typed handler and route key metadata for static checking.
    #[doc(hidden)]
    pub fn describe(&mut self, alias: &'static str, handler: &'static str, keys: RouteKeys) {
        self.metadata.insert(alias, (handler, keys));
    }

    /// Registers an optional handler-name resolver for names absent from the alias table.
    ///
    /// An app on a framework version exposing the named-route API can call it here.
    #[cfg(feature = "route-named")]
    pub fn with_named_router(
        mut self,
        router: impl Fn(&str, RouteArguments<'_>) -> laravel::Result<String> + Send + Sync + 'static,
    ) -> Self {
        self.named_router = Some(Box::new(router));
        self
    }

    /// Builds the URL for an alias with the framework, returning a relative path if requested.
    pub fn route(
        &self,
        name: &str,
        params: RouteArguments<'_>,
        absolute: bool,
    ) -> laravel::Result<String> {
        require_context("route()")?;

        let url = match self.aliases.get(name) {
            Some(build) => build(params)?,
            None => self.build_named(name, params)?,
        };
        Ok(if absolute { url } else { relative_url(&url) })
    }

    /// Builds a URL for a handler registered by [`routes!`](crate::routes).
    ///
    /// The handler may be named by its full Rust path or an unambiguous `::` suffix.
    pub fn action(
        &self,
        handler: &str,
        params: RouteArguments<'_>,
        absolute: bool,
    ) -> laravel::Result<String> {
        require_context("action()")?;
        let name = self.action_alias(handler).map_err(fail)?;
        self.route(name, params, absolute)
    }

    pub(crate) fn action_alias(&self, handler: &str) -> Result<&'static str, &'static str> {
        let mut matches = self.metadata.iter().filter(|(_, (path, _))| {
            *path == handler
                || path
                    .strip_suffix(handler)
                    .is_some_and(|prefix| prefix.ends_with("::"))
        });
        let Some((&name, &(path, _))) = matches.next() else {
            return Err("unknown route handler");
        };
        if matches.any(|(_, (other, _))| *other != path) {
            return Err("ambiguous route handler");
        }
        Ok(name)
    }

    fn build_named(&self, _name: &str, _params: RouteArguments<'_>) -> laravel::Result<String> {
        #[cfg(feature = "route-named")]
        if let Some(router) = &self.named_router {
            return router(_name, _params);
        }
        Err(fail("unknown route alias"))
    }

    /// The registered aliases, in lexical order.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.aliases.keys().copied()
    }
}

/// Builds a URL to a path using the current framework context.
pub fn url(path: &str) -> laravel::Result<String> {
    require_context("url()")?;
    Ok(laravel::url::to(path))
}

/// Builds an HTTPS URL for a relative path, optionally appending percent-encoded segments.
pub fn secure_url(path: &str, segments: &[String]) -> laravel::Result<String> {
    require_context("secure_url()")?;
    let origin = laravel::url::to("/");
    let url = laravel::url::to(path);
    if url == path {
        return Ok(url);
    }
    let tail = url.strip_prefix(&origin).unwrap_or(&url);
    let secure = origin
        .split_once("://")
        .map_or(origin.as_str(), |(_, host)| host);
    let (path, query) = tail
        .split_once('?')
        .map_or((tail, None), |(path, query)| (path, Some(query)));
    let mut result = format!("https://{secure}");
    let path = path.trim_end_matches('/');
    result.push_str(path);
    for segment in segments {
        result.push('/');
        for byte in segment.bytes() {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                result.push(char::from(byte));
            } else {
                use std::fmt::Write as _;
                let _ = write!(result, "%{byte:02X}");
            }
        }
    }
    while result.ends_with('/') {
        result.pop();
    }
    if let Some(query) = query {
        result.push('?');
        result.push_str(query);
    }
    Ok(result)
}

/// Builds a URL to an asset, using the application's resolver when provided.
pub fn asset(path: &str, resolver: Option<&dyn Fn(&str) -> String>) -> laravel::Result<String> {
    match resolver {
        Some(resolve) => Ok(resolve(path)),
        None => url(&format!("/{}", path.trim_start_matches('/'))),
    }
}

fn require_context(helper: &str) -> laravel::Result<()> {
    Context::current()
        .ok_or_else(|| fail(format!("{helper} requires a Laravel application context")))?;
    Ok(())
}

fn relative_url(absolute: &str) -> String {
    let Some((_, rest)) = absolute.split_once("://") else {
        return absolute.to_owned();
    };
    match rest.find(['/', '?', '#']).map(|start| &rest[start..]) {
        Some(path) if path.starts_with('/') => path.to_owned(),
        Some(suffix) => format!("/{suffix}"),
        None => "/".to_owned(),
    }
}

thread_local! {
    static ACTIVE_ROUTE_ALIAS: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

pub(crate) struct RouteAliasScope(Option<Option<String>>);

impl RouteAliasScope {
    pub(crate) fn enter(alias: Option<String>) -> Self {
        Self(ACTIVE_ROUTE_ALIAS.replace(Some(alias)))
    }
}

impl Drop for RouteAliasScope {
    fn drop(&mut self) {
        ACTIVE_ROUTE_ALIAS.replace(self.0.take());
    }
}

/// Publishes the current alias for the views rendered during a framework request.
pub fn share_route_alias(alias: &str) {
    laravel::view::share(ROUTE_ALIAS_KEY, alias);
    if Context::current().is_some() {
        laravel::context::add_hidden(ROUTE_ALIAS_KEY, alias);
    }
}

/// Returns the current route's alias, if one was published for this request or render.
///
/// Inside an active Blade render (including nested renders, recorded-view replays, and
/// selected region updates), this reads the exact route alias snapshot used by `route_is()`.
/// Outside a render, it reads the alias published via [`share_route_alias`] for the active
/// Laravel context.
pub fn current_route_alias() -> Option<String> {
    if let Some(active) = ACTIVE_ROUTE_ALIAS.with_borrow(Clone::clone) {
        return active;
    }
    Context::current().and_then(|_| laravel::context::get_hidden(ROUTE_ALIAS_KEY))
}

/// Whether the current alias matches a case-sensitive pattern with zero or more asterisks.
pub fn route_is(alias: Option<&str>, pattern: &str) -> bool {
    let Some(alias) = alias else { return false };
    let Some((prefix, remaining)) = pattern.split_once('*') else {
        return alias == pattern;
    };
    let (middle, suffix) = remaining
        .rsplit_once('*')
        .map_or((None, remaining), |(middle, suffix)| (Some(middle), suffix));
    let Some(mut alias) = alias
        .strip_prefix(prefix)
        .and_then(|tail| tail.strip_suffix(suffix))
    else {
        return false;
    };
    if let Some(middle) = middle {
        for part in middle.split('*') {
            let Some((_, rest)) = alias.split_once(part) else {
                return false;
            };
            alias = rest;
        }
    }
    true
}

/// Adapts a template argument into the framework's route parameter contract.
#[doc(hidden)]
pub struct RouteArgument<'a> {
    value: &'a Value,
    key: Option<&'static str>,
}

impl<'a> RouteArgument<'a> {
    /// Wraps a JSON argument, with the alias's declared model key if there is one.
    pub fn new(value: &'a Value, key: Option<&'static str>) -> Self {
        Self { value, key }
    }
}

impl RouteParam for RouteArgument<'_> {
    fn to_route_param(&self) -> String {
        match (self.key, self.value) {
            (Some(key), Value::Object(model)) => {
                model.get(key).map(query_value).unwrap_or_default()
            }
            (_, value) => query_value(value),
        }
    }

    fn __to_route_field(&self, field: Option<&str>) -> Result<String, String> {
        let value = match self.value {
            Value::Object(model) => {
                let key = field
                    .or(self.key)
                    .ok_or("model parameter needs a declared route key")?;
                model
                    .get(key)
                    .ok_or_else(|| format!("model parameter has no field '{key}'"))?
            }
            value => value,
        };
        match value {
            Value::Array(_) | Value::Object(_) => {
                Err("expected a scalar route parameter".to_owned())
            }
            value => Ok(query_value(value)),
        }
    }
}

fn query_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

/// Builds a route alias table from typed framework handler functions.
///
/// The optional braces list placeholder names in URI order, including any domain placeholders.
/// Declare a key with `placeholder: key` to allow a model object for that placeholder. A field
/// explicitly named in the framework URI takes precedence. The named argument form matches
/// these declarations by placeholder name.
///
/// ```
/// # async fn index() {}
/// # async fn show() {}
/// let aliases = oxblade_laravel::routes! {
///     "posts.index" => index,
///     "posts.show" => show { locale, post: slug },
/// };
/// assert_eq!(aliases.names().collect::<Vec<_>>(), ["posts.index", "posts.show"]);
/// ```
#[macro_export]
macro_rules! routes {
    () => { $crate::RouteAliases::new() };
    (@key) => { None };
    (@key $key:ident) => { Some(stringify!($key)) };
    ($($alias:literal => $handler:path $({ $($param:ident $(: $key:ident)?),* $(,)? })?),+ $(,)?) => {{
        let mut aliases = $crate::RouteAliases::new();
        $(
            aliases.describe(
                $alias,
                std::any::type_name_of_val(&$handler),
                &[$($((stringify!($param), $crate::routes!(@key $($key)?)),)*)?],
            );
            aliases.insert($alias, |args| {
                use $crate::__private::{RouteArgument, fail, route};
                let keys: &[(&str, Option<&str>)] = &[
                    $($((stringify!($param), $crate::routes!(@key $($key)?)),)*)?
                ];
                let positional = |index, value| {
                    let key = keys.get(index).and_then(|&(_, key)| key);
                    RouteArgument::new(value, key)
                };
                match args {
                    $crate::RouteArguments::Named(values) => {
                        let params: Vec<_> = values.iter().map(|(name, value)| {
                            let key = keys.iter().find(|&&(param, _)| param == name).and_then(|&(_, key)| key);
                            (name, RouteArgument::new(value, key))
                        }).collect();
                        route($handler, params)
                    }
                    $crate::RouteArguments::None | $crate::RouteArguments::Positional([]) => route($handler, ()),
                    $crate::RouteArguments::One(a) | $crate::RouteArguments::Positional([a]) => {
                        route($handler, positional(0usize, a))
                    }
                    $crate::RouteArguments::Positional([a, b]) => {
                        route($handler, (positional(0usize, a), positional(1usize, b)))
                    }
                    $crate::RouteArguments::Positional([a, b, c]) => {
                        route($handler, (positional(0usize, a), positional(1usize, b), positional(2usize, c)))
                    }
                    $crate::RouteArguments::Positional([a, b, c, d]) => {
                        route($handler, (
                            positional(0usize, a), positional(1usize, b), positional(2usize, c),
                            positional(3usize, d),
                        ))
                    }
                    $crate::RouteArguments::Positional(_) => {
                        Err(fail(concat!("route '", $alias, "' supports up to four positional arguments")))
                    }
                }
            });
        )*
        aliases
    }};
}
