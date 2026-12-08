//! Built-in PHP and Laravel call translations.

use std::collections::BTreeSet;

use mago_syntax::cst::*;

use crate::php::{
    COLLECTION_OBJECT, IO, Issue, Result, Translator, Ty, UNPROVEN_GROUP, UNSUPPORTED, Value,
    WriteShape, closure_arity, direct, identifier, literal_items, literal_string, member_name,
    name, string, ungroup,
};

impl Translator<'_> {
    pub(crate) fn arguments(&mut self, list: &ArgumentList<'_>) -> Result<Vec<Value>> {
        self.arguments_with_maps(list, None)
    }

    pub(crate) fn arguments_with_maps(
        &mut self,
        list: &ArgumentList<'_>,
        maps: Option<&BTreeSet<usize>>,
    ) -> Result<Vec<Value>> {
        list.arguments
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                let mut translate = |value| {
                    if maps.is_some_and(|maps| maps.contains(&(index + 1))) {
                        self.array_as_map(value)
                    } else {
                        self.expr(value)
                    }
                };
                match arg {
                    Argument::Positional(p) if p.ellipsis.is_none() => translate(p.value),
                    Argument::Named(n) => {
                        let v = translate(n.value)?;
                        Ok(Value::new(
                            format!("{}: {}", self.raw(&n.name), v.code),
                            Ty::Unknown,
                        ))
                    }
                    _ => Err(Issue(
                        "php-raw",
                        "write explicit positional or named arguments or call a helper. PHP unpacking can determine argument names and arity at runtime",
                    )),
                }
            })
            .collect()
    }

    pub(crate) fn call(&mut self, call: &Call<'_>) -> Result<Value> {
        match call {
            Call::Function(f) => {
                if let Some(raw) = direct(f.function) {
                    let callable = name(raw);
                    if let Some(path) = Self::mapped(&self.config.helpers, raw) {
                        let args = self.arguments(&f.argument_list)?;
                        return Ok(self.typed(format!("{path}({})", join(&args)), Ty::Unknown));
                    }
                    if let Some(ty @ (Ty::Callable | Ty::TemplateClosure)) =
                        self.variables.get(&callable)
                    {
                        if *ty == Ty::TemplateClosure
                            && f.argument_list
                                .arguments
                                .iter()
                                .any(|argument| matches!(argument, Argument::Named(_)))
                        {
                            return Err(Issue(
                                "closure-call",
                                "pass positional arguments to a template closure; named call arguments need a port",
                            ));
                        }
                        let returns = if *ty == Ty::TemplateClosure {
                            Ty::Html
                        } else {
                            Ty::Unknown
                        };
                        return Ok(call_value(
                            &callable,
                            &self.arguments(&f.argument_list)?,
                            returns,
                        ));
                    }
                    return Err(Issue(
                        "unknown-helper",
                        "add the component or view callable to [helpers], or declare it as callable in [types]. Its implementation belongs to the application",
                    ));
                }
                self.function(self.raw(f.function), &f.argument_list)
            }
            Call::Method(m) => {
                if let Some(result) =
                    self.proxy_method(m.object, &m.method, &m.argument_list, false)?
                {
                    return Ok(result);
                }
                self.method(m.object, member_name(&m.method)?, &m.argument_list, ".")
            }
            Call::NullSafeMethod(m) => {
                if let Some(result) =
                    self.proxy_method(m.object, &m.method, &m.argument_list, true)?
                {
                    return Ok(result);
                }
                self.method(m.object, member_name(&m.method)?, &m.argument_list, "?.")
            }
            Call::StaticMethod(s) => {
                let original = self.raw(s.class);
                let class = self.class(original);
                let method = member_name(&s.method)?;
                let key = format!("{class}::{method}");
                if let Some(mapped) = Self::mapped(&self.config.helpers, &key).or_else(|| {
                    Self::mapped(&self.config.helpers, &format!("{original}::{method}"))
                }) {
                    let args = self.arguments(&s.argument_list)?;
                    return Ok(call_value(mapped, &args, Ty::Unknown));
                }
                let normalized = class.trim_start_matches('\\');
                let leaf = normalized.rsplit('\\').next().unwrap_or(normalized);
                let lower = method.to_ascii_lowercase();
                let prefix = match normalized {
                    "Str" | "Illuminate\\Support\\Str" => "str",
                    "Number" | "Illuminate\\Support\\Number" => "number",
                    "Arr" | "Illuminate\\Support\\Arr" => "arr",
                    "Collection" | "Illuminate\\Support\\Collection" => {
                        let args = self.arguments(&s.argument_list)?;
                        return match (lower.as_str(), args.as_slice()) {
                            ("make", [v]) => Ok(Value::collect(v)),
                            ("make" | "empty", []) => {
                                Ok(Value::new("php::collect()", Ty::Collection))
                            }
                            ("wrap", [v]) => Ok(Value::new(
                                format!("php::collection_wrap({})", v.code),
                                Ty::Collection,
                            )),
                            ("wrap", []) => Ok(Value::new("php::collect()", Ty::Collection)),
                            _ => Err(Issue(
                                "static-call",
                                "move this Collection factory call to the view model or map it in [helpers]",
                            )),
                        };
                    }
                    "Js" | "Illuminate\\Support\\Js" if lower == "from" => {
                        return Ok(call_value(
                            "js",
                            &self.arguments(&s.argument_list)?,
                            Ty::Html,
                        ));
                    }
                    "Carbon"
                    | "CarbonImmutable"
                    | "Illuminate\\Support\\Carbon"
                    | "Carbon\\Carbon"
                    | "Carbon\\CarbonImmutable" => {
                        let helper = match lower.as_str() {
                            "parse" => "date",
                            "now" => "now",
                            _ => {
                                return Err(Issue(
                                    "static-call",
                                    "map the Carbon factory in [helpers] or supply the date as a view field. The CLI has no equivalent date factory",
                                ));
                            }
                        };
                        return Ok(call_value(
                            helper,
                            &self.arguments(&s.argument_list)?,
                            Ty::Date,
                        ));
                    }
                    _ => {
                        if let Some(path) = Self::mapped(&self.config.classes, &class) {
                            let args = self.arguments(&s.argument_list)?;
                            return Ok(call_value(
                                &format!("{path}::{}", name(method)),
                                &args,
                                Ty::Unknown,
                            ));
                        }
                        if normalized.contains("\\Models\\")
                            && matches!(
                                lower.as_str(),
                                "where"
                                    | "find"
                                    | "findorfail"
                                    | "query"
                                    | "get"
                                    | "all"
                                    | "latest"
                                    | "first"
                                    | "count"
                                    | "create"
                                    | "update"
                                    | "delete"
                                    | "with"
                                    | "select"
                                    | "orderby"
                                    | "paginate"
                                    | "pluck"
                            )
                            || matches!(
                                leaf,
                                "DB" | "Cache"
                                    | "Http"
                                    | "Storage"
                                    | "File"
                                    | "Redis"
                                    | "Mail"
                                    | "Log"
                                    | "Artisan"
                                    | "Queue"
                                    | "Schema"
                            )
                        {
                            return Err(IO);
                        }
                        if matches!(leaf, "Auth" | "Gate") {
                            return Err(Issue(
                                "auth",
                                "expose the required auth result in the rendering context and map this access in [shared]. The converter cannot choose the user or guard",
                            ));
                        }
                        if leaf == "Request" {
                            return Err(Issue(
                                "request",
                                "expose the required request value from the rendering context and map this access in [shared]. Views have no PHP request object",
                            ));
                        }
                        if leaf == "Feature" && lower == "active" {
                            return Ok(call_value(
                                "feature",
                                &self.arguments(&s.argument_list)?,
                                Ty::Bool,
                            ));
                        }
                        return Err(Issue(
                            "static-call",
                            "map the class in [classes] or register and map the specific call in [helpers]. Its implementation belongs to the application",
                        ));
                    }
                };
                let args = self.arguments(&s.argument_list)?;
                if prefix == "str"
                    && lower == "of"
                    && let [only] = &args[..]
                {
                    return Ok(Value::new(only.wrap(90), Ty::String));
                }
                let method = match (prefix, lower.as_str()) {
                    ("str", "upper") => "upper".into(),
                    ("str", "lower") => "lower".into(),
                    _ => name(method),
                };
                if prefix == "arr" && matches!(method.as_str(), "forget" | "pull") {
                    return Err(COLLECTION_MUTATION);
                }
                if prefix == "arr" && method == "except" && !flat_keys(&s.argument_list, 1) {
                    return Err(UNPROVEN_COLLECTION_KEY);
                }
                let ty = match prefix {
                    "str"
                        if matches!(
                            method.as_str(),
                            "contains"
                                | "starts_with"
                                | "ends_with"
                                | "is"
                                | "is_uuid"
                                | "is_ulid"
                                | "is_json"
                        ) =>
                    {
                        Ty::Bool
                    }
                    "str" if method == "length" => Ty::Int,
                    "str" if matches!(method.as_str(), "explode" | "split" | "match_all") => {
                        Ty::List
                    }
                    "str" => Ty::String,
                    "number" if matches!(method.as_str(), "clamp" | "pairs") => Ty::Unknown,
                    "number" => Ty::String,
                    _ => Ty::Unknown,
                };
                Ok(call_value(&format!("{prefix}::{method}"), &args, ty))
            }
        }
    }

    fn is_html_builder_root(&self, expr: &Expression<'_>) -> bool {
        let inner = ungroup(expr);
        let Expression::Call(Call::Function(call)) = inner else {
            return false;
        };
        direct(call.function).is_none()
            && call.argument_list.arguments.is_empty()
            && self
                .raw(call.function)
                .trim_start_matches('\\')
                .eq_ignore_ascii_case("html")
            && Self::mapped(&self.config.helpers, self.raw(call.function)).is_none()
            && Self::mapped(&self.config.shared, self.raw(inner)).is_none()
    }

    fn method(
        &mut self,
        object: &Expression<'_>,
        original: &str,
        list: &ArgumentList<'_>,
        arrow: &str,
    ) -> Result<Value> {
        let raw = self.raw(object);
        let mapping = format!("{raw}{}{original}", if arrow == "." { "->" } else { "?->" });
        if let Some(mapped) = Self::mapped(&self.config.shared, &mapping) {
            let args = self.arguments(list)?;
            return Ok(self.typed(format!("{mapped}({})", join(&args)), Ty::Unknown));
        }
        if self.is_html_builder_root(object) {
            return Err(Issue(
                "html-builder",
                "replace this spatie/laravel-html fluent builder chain with a Blade component, plain HTML, or a custom helper in [helpers]",
            ));
        }
        let receiver = self.expr(object)?;
        let normal = name(original);
        if receiver.ty == Ty::UnprovenGroupedCollection {
            return Err(UNPROVEN_GROUP);
        }
        if receiver.ty.may_be_php_collection() {
            if matches!(normal.as_str(), "pull" | "forget") {
                return Err(COLLECTION_MUTATION);
            }
            if matches!(normal.as_str(), "only" | "except") && !flat_keys(list, 0) {
                return Err(UNPROVEN_COLLECTION_KEY);
            }
        }
        let mut args =
            if receiver.ty == Ty::Attributes && matches!(normal.as_str(), "class" | "style") {
                match list.arguments.as_slice() {
                    [Argument::Positional(p)] => match p.value {
                        Expression::Array(a) => vec![self.array(a.elements.iter(), true)?],
                        Expression::LegacyArray(a) => vec![self.array(a.elements.iter(), true)?],
                        _ => self.arguments(list)?,
                    },
                    _ => self.arguments(list)?,
                }
            } else {
                self.arguments(list)?
            };
        if receiver.ty.is_php_collection() || receiver.ty.is_collection() {
            return self.collection_method(object, &receiver, &normal, list, &args, arrow);
        }
        if receiver.ty == Ty::Unknown
            && matches!(
                normal.as_str(),
                "random" | "shuffle" | "lazy" | "each" | "each_spread"
            )
        {
            return Err(Issue(
                "collection-method",
                "perform this operation in the view model. Oxblade has no equivalent collection method",
            ));
        }
        if receiver.ty == Ty::Unknown
            && (matches!(normal.as_str(), "appends" | "on_each_side")
                || (normal == "fragment" && !args.is_empty()))
        {
            return Err(IO);
        }
        if matches!(
            normal.as_str(),
            "save"
                | "delete"
                | "update"
                | "load"
                | "load_missing"
                | "refresh"
                | "replicate"
                | "paginate"
                | "query"
        ) && receiver.ty == Ty::Unknown
        {
            return Err(IO);
        }
        if arrow == "."
            && let Some(value) = self.collection_comparison(&receiver, &normal, list, &args)?
        {
            return Ok(value);
        }
        // A known Collection is handled above. These common operations can
        // also run against a list or map supplied without a type declaration.
        if receiver.ty == Ty::Unknown
            && matches!(
                normal.as_str(),
                "values"
                    | "map"
                    | "pluck"
                    | "join"
                    | "implode"
                    | "filter"
                    | "reject"
                    | "keys"
                    | "slice"
                    | "skip"
                    | "reverse"
                    | "take"
                    | "chunk"
            )
        {
            return self.collection_method(object, &receiver, &normal, list, &args, arrow);
        }
        if receiver.ty == Ty::Unknown && key_sensitive_method(&normal) {
            return Err(Issue(
                "collection-method",
                "declare the receiver as a collection in [types] or precompute this operation. The converter cannot infer which PHP collection keys it keeps",
            ));
        }
        let (method, negated) = match normal.as_str() {
            "count" => ("len", false),
            "reverse" => ("rev", false),
            "implode" => ("join", false),
            "is_not_empty" if arrow == "." && !matches!(receiver.ty, Ty::Html | Ty::Attributes) => {
                ("is_empty", true)
            }
            "to_iso8601_string" | "to_iso_8601_string" => ("to_iso_string", false),
            _ => (&*normal, false),
        };
        let ty = match method {
            "len" | "first_item" | "last_item" | "total" | "current_page" | "last_page"
            | "per_page" => Ty::Int,
            "is_empty" | "is_not_empty" | "is_past" | "is_today" | "is_future"
            | "has_actual_content" | "has_pages" | "has_more_pages" | "has" | "has_any"
            | "missing" | "any" | "contains" | "contains_strict" | "starts_with" | "ends_with" => {
                Ty::Bool
            }
            "join" | "implode" | "to_json" | "to_pretty_json" | "to_css_classes"
            | "to_css_styles" | "query" | "format" | "translated_format" | "iso_format"
            | "to_date_string" | "to_iso_string" | "diff_for_humans" | "to_uppercase"
            | "to_lowercase" => Ty::String,
            "to_html" | "links" => Ty::Html,
            _ if receiver.ty == Ty::Attributes
                && matches!(
                    method,
                    "class"
                        | "style"
                        | "merge"
                        | "only"
                        | "except"
                        | "filter"
                        | "where_starts_with"
                        | "where_doesnt_start_with"
                        | "only_props"
                        | "except_props"
                        | "prepends"
                ) =>
            {
                Ty::Attributes
            }
            _ if receiver.ty == Ty::Date
                && (method.starts_with("add_")
                    || method.starts_with("sub_")
                    || method.starts_with("start_of_")
                    || method.starts_with("end_of_")) =>
            {
                Ty::Date
            }
            "values" | "keys" | "chunk" => Ty::List,
            _ if receiver.ty == Ty::String => Ty::String,
            _ => Ty::Unknown,
        };
        // Filament's Action getter returns an array by value. The
        // registered view-model method has the same outer-array contract.
        let extra_attributes = self.wp72()
            && normal == "get_extra_attributes"
            && args.is_empty()
            && direct(ungroup(object)).is_some_and(|raw| name(raw) == "action")
            && receiver.ty == Ty::Unknown;
        let receiver = if normal == "implode" && args.len() == 2 {
            let field = args.remove(0);
            let projection = if field.code.starts_with('|') {
                "map"
            } else {
                "pluck"
            };
            format!("{}{arrow}{projection}({})", receiver.wrap(90), field.code)
        } else if matches!(
            method,
            "format"
                | "translated_format"
                | "iso_format"
                | "diff_for_humans"
                | "to_date_string"
                | "to_iso_string"
        ) && receiver.ty == Ty::Unknown
            && receiver.code != "date"
            && arrow == "."
        {
            format!("date({})", receiver.code)
        } else {
            receiver.wrap(90)
        };
        if normal == "implode" && args.is_empty() {
            args.push(Value::new("''", Ty::String));
        }
        let prefix = if negated { "!" } else { "" };
        let code = format!("{prefix}{receiver}{arrow}{method}({})", join(&args));
        let ty = if arrow == "?." { ty.nullable() } else { ty };
        let result = self.typed(code, ty).at(if negated { 80 } else { 100 });
        Ok(if extra_attributes {
            let mut shape = WriteShape::array_with_unknown_items();
            shape.caller_items = true;
            result.with_write_shape(shape)
        } else {
            result
        })
    }

    fn collection_method(
        &mut self,
        object: &Expression<'_>,
        receiver: &Value,
        method: &str,
        list: &ArgumentList<'_>,
        args: &[Value],
        arrow: &str,
    ) -> Result<Value> {
        const PENDING: Issue = Issue(
            "collection-method",
            "compute this collection operation in the view model or rewrite it with explicit keys and comparisons. The converter cannot preserve this Laravel overload",
        );
        if list
            .arguments
            .iter()
            .any(|arg| matches!(arg, Argument::Named(_)))
        {
            return Err(PENDING);
        }
        if matches!(
            method,
            "pop"
                | "shift"
                | "pull"
                | "splice"
                | "get_or_put"
                | "offset_set"
                | "offset_unset"
                | "transform"
                | "push"
                | "add"
                | "unshift"
                | "prepend"
                | "put"
                | "forget"
        ) {
            return Err(COLLECTION_MUTATION);
        }

        let group = receiver.ty.group_item();
        let selection = group.map_or(Ty::Unknown, Ty::nullable);
        let collection = receiver.ty.required_collection();
        let preserving = matches!(
            method,
            "collect"
                | "to_base"
                | "values"
                | "skip"
                | "slice"
                | "take"
                | "reverse"
                | "only"
                | "except"
        );
        if group.is_some()
            && !preserving
            && !matches!(
                (method, args),
                (
                    "count" | "is_empty" | "is_not_empty" | "first" | "last" | "keys" | "to_json",
                    []
                ) | (
                    "get" | "offset_get" | "offset_exists" | "has" | "has_any",
                    [_]
                ) | ("get", [_, Value { ty: Ty::None, .. }])
                    | ("chunk", _)
            )
        {
            return Err(PENDING);
        }

        // Helpers need a branch for null-safe calls so their arguments are not
        // evaluated when PHP would short-circuit the receiver.
        let null_safe = arrow == "?.";
        let binding = self.fresh_binding("_oxblade_collection");
        let input = if null_safe {
            Value::new(binding.clone(), Ty::Collection)
        } else {
            Value::new(receiver.wrap(90), Ty::Collection)
        }
        .with_collection_path(receiver);
        let direct = |name, ty| method_value(&input, name, args, ty);
        let original_arg = |index| match list.arguments.get(index) {
            Some(Argument::Positional(arg)) => Some(ungroup(arg.value)),
            _ => None,
        };
        let one_arg_closure = || {
            original_arg(0)
                .and_then(closure_arity)
                .is_some_and(|arity| arity <= 1)
        };
        let item_ty = self.item_type(receiver, "");
        let item_ty = if item_ty != Ty::Unknown {
            item_ty
        } else if receiver.collection_items != Ty::Unknown {
            receiver.collection_items
        } else {
            self.collection_argument(object)
                .map_or(Ty::Unknown, literal_items)
        };
        let key = |value: &Value| matches!(value.ty, Ty::Int | Ty::String);
        let keys = || match args {
            [arg] if key(arg) || arg.ty == Ty::None => true,
            [arg] if arg.ty == Ty::List => original_arg(0).is_some_and(|e| {
                matches!(literal_items(e), Ty::Int | Ty::String) || arg.code == "[]"
            }),
            _ => false,
        };
        let keyed = || {
            let item = self.fresh_binding("_oxblade_item");
            let key = self.fresh_binding("_oxblade_key");
            format!(
                "{}.map_with_keys(|{item}, {key}| ({{ [{key}]: {item} }}))",
                input.code
            )
        };
        let from_keyed = |operation: &str, values: &[Value]| {
            Value::new(
                format!(
                    "php::array_slice({}.{}({}), 0, None, true)",
                    keyed(),
                    operation,
                    join(values)
                ),
                Ty::Collection,
            )
        };

        let result = match (method, args) {
            ("count", []) => direct("len", Ty::Int),
            ("is_empty" | "is_not_empty", []) => direct(method, Ty::Bool),
            ("all", []) => direct(method, Ty::List),
            ("collect" | "to_base" | "values", []) => direct(method, Ty::Collection),
            ("first" | "last", []) => direct(method, selection),
            ("first" | "last" | "contains" | "some" | "doesnt_contain", [predicate])
                if original_arg(0)
                    .and_then(closure_arity)
                    .is_some_and(|arity| arity <= 2) =>
            {
                let item = self.fresh_binding("_oxblade_item");
                let key = self.fresh_binding("_oxblade_key");
                let callback_args = match original_arg(0).and_then(closure_arity) {
                    Some(0) => String::new(),
                    Some(1) => item.clone(),
                    _ => format!("{item}, php::array_key({key})"),
                };
                Value::new(
                    format!(
                        "{}.{method}(|{item}, {key}| php::boolval(({})({callback_args})))",
                        input.code, predicate.code
                    ),
                    if matches!(method, "first" | "last") {
                        Ty::Unknown
                    } else {
                        Ty::Bool
                    },
                )
            }
            ("get" | "offset_get", [index]) if key(index) => direct(method, selection),
            ("get", [index, fallback]) if key(index) && fallback.ty != Ty::Callable => {
                direct(method, selection)
            }
            ("offset_exists", [index]) if key(index) => direct(method, Ty::Bool),
            ("has" | "has_any", _) if keys() && args[0].ty != Ty::None => direct(method, Ty::Bool),
            ("keys", []) => Value::new(format!("php::array_keys({})", input.code), Ty::Collection),
            ("filter", [] | [_]) if args.is_empty() || args[0].code == "None" => {
                Value::new(format!("php::array_filter({})", input.code), Ty::Collection)
            }
            ("filter" | "reject", [callback]) if one_arg_closure() => {
                let (params, body) = callback.code.split_once("| ").ok_or(PENDING)?;
                let negate = if method == "reject" { "!" } else { "" };
                Value::new(
                    format!(
                        "php::array_filter({}, {params}| {negate}php::boolval({body}))",
                        input.code
                    ),
                    Ty::Collection,
                )
            }
            ("reject", [] | [_])
                if args.is_empty()
                    || args[0].ty.is_numeric()
                    || matches!(args[0].ty, Ty::Bool | Ty::String | Ty::None) =>
            {
                let item = self.fresh_binding("_oxblade_item");
                let needle = self.fresh_binding("_oxblade_needle");
                let predicate = |input: &str, needle: &str| {
                    format!("php::array_filter({input}, |{item}| !php::loose_eq({item}, {needle}))")
                };
                let code = if let [value] = args {
                    let collection = self.fresh_binding("_oxblade_input");
                    format!(
                        "(|{collection}, {needle}| {})({}, {})",
                        predicate(&collection, &needle),
                        input.code,
                        value.code
                    )
                } else {
                    predicate(&input.code, "true")
                };
                Value::new(code, Ty::Collection)
            }
            ("where" | "first_where" | "contains" | "some" | "doesnt_contain", [_, _]) => self
                .collection_comparison(&input, method, list, args)?
                .ok_or(PENDING)?,
            ("where_null" | "where_not_null", [] | [_])
                if args.is_empty()
                    || args[0].code == "None"
                    || original_arg(0).and_then(literal_string).is_some() =>
            {
                let item = self.fresh_binding("_oxblade_item");
                let subject = if let [field] = args
                    && field.ty == Ty::String
                {
                    let helper = if self.wp72() && receiver.write_shape.member(None).proven_plain()
                    {
                        "php::data_get"
                    } else {
                        "data_get"
                    };
                    format!("{helper}({item}, {})", field.code)
                } else {
                    item.clone()
                };
                let negate = if method == "where_null" { "!" } else { "" };
                Value::new(
                    format!(
                        "php::array_filter({}, |{item}| {negate}isset({subject}))",
                        input.code
                    ),
                    Ty::Collection,
                )
            }
            ("skip" | "slice", [offset]) => Value::new(
                format!(
                    "php::array_slice({}, {}, None, true)",
                    input.code, offset.code
                ),
                Ty::Collection,
            ),
            ("slice", [offset, length]) => Value::new(
                format!(
                    "php::array_slice({}, {}, {}, true)",
                    input.code, offset.code, length.code
                ),
                Ty::Collection,
            ),
            ("take", [limit]) if limit.ty == Ty::Int => {
                let count = self.fresh_binding("_oxblade_count");
                let items = self.fresh_binding("_oxblade_input");
                Value::new(
                    format!(
                        "(|{items}, {count}| if {count} < 0 {{ php::array_slice({items}, {count}, -{count}, true) }} else {{ php::array_slice({items}, 0, {count}, true) }})({}, {})",
                        input.code, limit.code
                    ),
                    Ty::Collection,
                )
            }
            ("chunk", [size]) | ("chunk", [size, Value { ty: Ty::Bool, .. }])
                if size.ty == Ty::Int =>
            {
                Value::new(
                    format!("php::collection_chunk({}, {})", input.code, join(args)),
                    Ty::GroupedCollection(receiver.ty.group_depth() + 1),
                )
            }
            ("only" | "except", _) if keys() => from_keyed(method, args),
            ("reverse", []) => from_keyed("rev", args),
            ("sort" | "sort_desc", []) if item_ty == Ty::Int => from_keyed(method, args),
            ("sort_by" | "sort_by_desc", [selector])
                if original_arg(0)
                    .and_then(literal_string)
                    .is_some_and(|field| {
                        identifier(field)
                            && (self.item_type(receiver, field) == Ty::Int
                                || collection_field_items(self.collection_argument(object), field)
                                    == Ty::Int)
                    })
                    || item_ty == Ty::Int
                        && one_arg_closure()
                        && identity_callback(&selector.code) =>
            {
                from_keyed(method, args)
            }
            ("unique" | "unique_strict", []) if item_ty == Ty::Int => {
                from_keyed("unique_strict", args)
            }
            ("map", [_]) if one_arg_closure() => direct(method, Ty::Collection),
            ("map", [callback]) if original_arg(0).and_then(closure_arity) == Some(2) => {
                let item = self.fresh_binding("_oxblade_item");
                let key = self.fresh_binding("_oxblade_key");
                Value::new(
                    format!(
                        "{}.map(|{item}, {key}| ({})({item}, php::array_key({key})))",
                        input.code, callback.code
                    ),
                    Ty::Collection,
                )
            }
            ("pluck", [field]) if field.ty == Ty::String => direct(method, Ty::Collection),
            ("pluck", [field] | [field, _])
                if matches!(field.ty, Ty::String | Ty::Int | Ty::None)
                    && args
                        .get(1)
                        .is_none_or(|key| matches!(key.ty, Ty::String | Ty::None)) =>
            {
                Value::new(
                    format!("php::collection_pluck({}, {})", input.code, join(args)),
                    Ty::Collection,
                )
            }
            ("merge", [other]) if other.ty == Ty::List && self.packed_collection(object) => {
                direct(method, Ty::Collection)
            }
            ("concat", [other]) if other.ty.is_collection() && self.packed_collection(object) => {
                direct(method, Ty::Collection)
            }
            ("min" | "max", []) if matches!(item_ty, Ty::Int | Ty::Float) => {
                direct(method, Ty::Unknown)
            }
            ("join" | "implode", [glue])
                if glue.ty == Ty::String && matches!(item_ty, Ty::Int | Ty::String) =>
            {
                direct("join", Ty::String)
            }
            ("join" | "implode", [_] | [_, _])
                if args
                    .iter()
                    .all(|arg| matches!(arg.ty, Ty::String | Ty::None)) =>
            {
                // A nonempty final separator gives a single-item join the
                // original item's type rather than a string.
                let ty = if method == "join" && args.len() == 2 && args[1].code != "''" {
                    Ty::Unknown
                } else {
                    Ty::String
                };
                Value::new(
                    format!("php::collection_{method}({}, {})", input.code, join(args)),
                    ty,
                )
            }
            ("to_json", []) => Value::new(format!("php::json_encode({})", input.code), Ty::String),
            _ => return Err(PENDING),
        };

        let ty = if preserving && group.is_some() {
            collection
        } else {
            result.ty
        };
        let result = if null_safe {
            self.typed(
                format!(
                    "(|{binding}| if isset({binding}) {{ {} }} else {{ None }})({})",
                    result.code, receiver.code
                ),
                ty.nullable(),
            )
        } else {
            self.typed(result.code, ty)
        };
        Ok(match method {
            // A packed collection returns a PHP list by value. Appending to
            // the list is safe, but its items can still be handles.
            "all" if self.packed_collection(object) => {
                result.with_write_shape(WriteShape::array_with_unknown_items())
            }
            "collect" | "to_base" | "values" | "filter" | "reject" | "where" | "where_null"
            | "where_not_null" | "skip" | "slice" | "take" | "reverse" | "only" | "except"
            | "sort" | "sort_desc" | "sort_by" | "sort_by_desc" | "unique" | "unique_strict" => {
                result
                    .with_collection_path(receiver)
                    .with_collection_items(item_ty)
            }
            "keys" if args.is_empty() => {
                let mut shape = WriteShape::plain();
                shape.array_or_empty = true;
                result.with_write_shape(shape)
            }
            "get" | "offset_get" if args.len() == 1 => {
                result.with_write_shape(receiver.write_shape.unknown_projection())
            }
            "pluck" => {
                let item_ty = original_arg(0)
                    .and_then(literal_string)
                    .map_or(Ty::Unknown, |field| self.item_type(receiver, field));
                result.with_collection_items(item_ty)
            }
            _ => result,
        })
    }

    fn collection_argument<'e, 'php>(
        &self,
        object: &'e Expression<'php>,
    ) -> Option<&'e Expression<'php>> {
        let Expression::Call(Call::Function(call)) = ungroup(object) else {
            return None;
        };
        if !self
            .raw(call.function)
            .trim_start_matches('\\')
            .eq_ignore_ascii_case("collect")
        {
            return None;
        }
        let [Argument::Positional(arg)] = call.argument_list.arguments.as_slice() else {
            return None;
        };
        Some(arg.value)
    }

    fn packed_collection(&self, object: &Expression<'_>) -> bool {
        if self.collection_argument(object).is_some_and(packed_array) {
            return true;
        }
        let Expression::Call(Call::Method(call)) = ungroup(object) else {
            return false;
        };
        member_name(&call.method)
            .is_ok_and(|method| matches!(name(method).as_str(), "keys" | "values" | "chunk"))
    }

    fn collection_comparison(
        &self,
        receiver: &Value,
        method: &str,
        list: &ArgumentList<'_>,
        args: &[Value],
    ) -> Result<Option<Value>> {
        let (output, ty) = match method {
            "where" => ("where_by", Ty::Collection),
            "first_where" => ("first", Ty::Unknown),
            "contains" | "some" | "doesnt_contain" => (method, Ty::Bool),
            _ => return Ok(None),
        };
        // A two-argument call on a collection is a key and a loose equality
        // comparison. Typed numeric/boolean fields can use native equality.
        let [_, needle] = args else {
            return Ok(None);
        };
        if receiver.ty != Ty::Unknown && !receiver.ty.is_collection() {
            return Ok(None);
        }
        let [
            Argument::Positional(selector),
            Argument::Positional(expected),
        ] = list.arguments.as_slice()
        else {
            return Ok(None);
        };
        let Some(field) =
            literal_string(selector.value).filter(|field| field.split('.').all(identifier))
        else {
            return Err(Issue(
                "loose-compare",
                "choose a literal collection field or precompute the lookup in the view model. PHP data_get supports dynamic keys and wildcards",
            ));
        };
        let strict = self
            .item_type(receiver, field)
            .same_scalar_equality(needle.ty);
        if strict && method != "where" {
            return Ok(Some(method_value(receiver, method, args, ty)));
        }
        let item = self.fresh_binding("_oxblade_item");
        let project = format!("{item}.{field} ?? None");
        let select = |input: &str, expected: &str| {
            let comparison = if strict {
                format!("({project}) == {expected}")
            } else {
                format!("php::loose_eq({project}, {expected})")
            };
            let callback = format!("|{item}| {comparison}");
            if method == "where" {
                format!("php::array_filter({input}, {callback})")
            } else {
                format!("{input}.{output}({callback})")
            }
        };
        let value = if matches!(expected.value, Expression::Literal(_)) {
            select(&receiver.wrap(90), &needle.code)
        } else {
            let input = self.fresh_binding("_oxblade_input");
            let needle_binding = self.fresh_binding("_oxblade_needle");
            format!(
                "(|{input}, {needle_binding}| {})({}, {})",
                select(&input, &needle_binding),
                receiver.code,
                needle.code
            )
        };
        let value = Value::new(value, ty);
        Ok(Some(if method == "where" {
            value.with_collection_path(receiver)
        } else {
            value
        }))
    }

    fn function(&mut self, raw: &str, list: &ArgumentList<'_>) -> Result<Value> {
        if let Some(mapped) = Self::mapped(&self.config.helpers, raw) {
            return Ok(call_value(mapped, &self.arguments(list)?, Ty::Unknown));
        }
        let function = raw.trim_start_matches('\\').to_ascii_lowercase();
        match function.as_str() {
            "pow" | "array_merge" | "array_unique" => {
                return Err(Issue(
                    "php-function",
                    "map an equivalent in [helpers] or compute the PHP call in the view model",
                ));
            }
            "request" => {
                return Err(Issue(
                    "request",
                    "expose the required request value from the rendering context and map this access in [shared]. Views have no PHP request object",
                ));
            }
            "auth" => {
                return Err(Issue(
                    "auth",
                    "expose the required auth result in the rendering context and map this access in [shared]. The converter cannot choose the user or guard",
                ));
            }
            "view" => {
                return Err(Issue(
                    "composer",
                    "choose a Blade include or prepare the nested view in application code. Oxblade cannot construct a PHP view object",
                ));
            }
            "ini_get"
            | "ini_get_all"
            | "getenv"
            | "phpversion"
            | "php_uname"
            | "php_sapi_name"
            | "extension_loaded"
            | "memory_get_usage"
            | "memory_get_peak_usage" => {
                return Err(Issue(
                    "php-function",
                    "map this PHP runtime query in [helpers] or expose its value in [shared] in oxblade-migrate.toml. Oxblade templates cannot query the PHP runtime",
                ));
            }
            "file" | "fopen" | "fread" | "fwrite" | "file_get_contents" | "file_put_contents"
            | "file_exists" | "is_file" | "is_dir" | "glob" | "scandir" | "unlink" | "mkdir"
            | "exec" | "shell_exec" | "system" | "passthru" | "proc_open" | "curl_init"
            | "curl_exec" | "cache" | "redis" | "mail" | "logger" => return Err(IO),
            "compact" => {
                let keys = list
                    .arguments
                    .iter()
                    .map(|arg| match arg {
                        Argument::Positional(p) => literal_string(p.value)
                            .filter(|key| identifier(key))
                            .ok_or(UNSUPPORTED),
                        _ => Err(UNSUPPORTED),
                    })
                    .collect::<Result<Vec<_>>>()?;
                let entries = keys
                    .into_iter()
                    .map(|key| {
                        let var = name(key);
                        if var == key {
                            var
                        } else {
                            format!("{key}: {var}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                return Ok(Value::new(format!("{{ {entries} }}"), Ty::Map));
            }
            "app" => {
                if let [Argument::Positional(p)] = list.arguments.as_slice()
                    && let Expression::Access(Access::ClassConstant(c)) = p.value
                    && self.raw(&c.constant).eq_ignore_ascii_case("class")
                    && let Some(mapped) =
                        Self::mapped(&self.config.shared, &self.class(self.raw(c.class)))
                {
                    return Ok(Value::new(mapped, Ty::Unknown));
                }
                return Err(Issue(
                    "static-call",
                    "map the service in [shared] or inject a Rust service with @inject. Oxblade cannot resolve a PHP container binding",
                ));
            }
            _ => {}
        }
        if matches!(
            function.as_str(),
            "array_map" | "in_array" | "intdiv" | "array_sum"
        ) && list
            .arguments
            .iter()
            .any(|arg| matches!(arg, Argument::Named(_)))
        {
            return Err(Issue(
                "php-function",
                "write the arguments in their PHP positional order or pass the computed result from the view model. The conversion does not bind their PHP names",
            ));
        }
        if function == "preg_match" && list.arguments.len() > 2 {
            return Err(Issue(
                "php-function",
                "perform this match in the view model and pass in its result and captures. The PHP matches argument is passed by reference",
            ));
        }
        if function == "array_search" && !(2..=3).contains(&list.arguments.len()) {
            return Err(Issue(
                "php-function",
                "use the documented PHP argument count",
            ));
        }
        let mut args = self.arguments(list)?;
        translation_arguments(&function, &mut args);
        if function == "array_keys" && args.len() != 1 {
            return Err(Issue(
                "php-function",
                "select the matching keys in the view model. The PHP helper supports only the one-argument form",
            ));
        }
        if let [argument] = &args[..] {
            if function == "is_array" && argument.may_be_collection_object() {
                return Err(COLLECTION_OBJECT);
            }
            if function == "collect" && argument.ty == Ty::UnprovenGroupedCollection {
                return Err(UNPROVEN_GROUP);
            }
        }
        if let [argument] = &args[..]
            && argument.ty == Ty::Number
        {
            match function.as_str() {
                "abs" => {
                    return Ok(Value::new(
                        format!("php::abs({})", argument.code),
                        Ty::Number,
                    ));
                }
                "floor" | "ceil" => {
                    return Ok(Value::new(
                        format!("php::floatval({}).{function}()", argument.code),
                        Ty::Float,
                    ));
                }
                _ => {}
            }
        }
        let a = args.first();
        let method = match function.as_str() {
            "count" | "sizeof" if args.len() == 1 => Some(("len", Ty::Int)),
            "strlen" if args.len() == 1 && a.is_some_and(|v| v.ty == Ty::String) => {
                Some(("len", Ty::Int))
            }
            "array_values" if args.len() == 1 => Some(("values", Ty::List)),
            "strtoupper" | "strtolower"
                if args.len() == 1 && a.is_some_and(|v| v.ty == Ty::String) =>
            {
                Some((
                    if function == "strtoupper" {
                        "to_ascii_uppercase"
                    } else {
                        "to_ascii_lowercase"
                    },
                    Ty::String,
                ))
            }
            "array_sum" | "max" | "min"
                if args.len() == 1
                    && a.is_some_and(|v| {
                        self.variables.get(&format!("{}[]", v.code)) == Some(&Ty::Int)
                            || matches!(list.arguments.first(), Some(Argument::Positional(p))
                                if literal_items(p.value) == Ty::Int)
                    }) =>
            {
                Some((
                    if function == "array_sum" {
                        "sum"
                    } else {
                        function.as_str()
                    },
                    Ty::Int,
                ))
            }
            "abs" | "floor" | "ceil" if a.is_some_and(|v| matches!(v.ty, Ty::Int | Ty::Float)) => {
                Some((
                    function.as_str(),
                    if function == "abs" {
                        a.map_or(Ty::Unknown, |v| v.ty)
                    } else {
                        Ty::Float
                    },
                ))
            }
            "mb_strtolower" if args.len() == 1 => Some(("to_lowercase", Ty::String)),
            "mb_strtoupper" if args.len() == 1 => Some(("to_uppercase", Ty::String)),
            "str_contains" => Some(("contains", Ty::Bool)),
            "str_starts_with" => Some(("starts_with", Ty::Bool)),
            "str_ends_with" => Some(("ends_with", Ty::Bool)),
            _ => None,
        };
        if let (Some((method, ty)), Some(receiver)) = (method, a) {
            return Ok(method_value(receiver, method, &args[1..], ty));
        }
        match (function.as_str(), &args[..]) {
            ("session", []) => {
                return Err(Issue(
                    "session",
                    "use a key to read session data or move the session operation to application code. Oxblade does not expose a session object",
                ));
            }
            ("collect", [v]) => return Ok(Value::collect(v)),
            ("collect", []) => return Ok(Value::new("php::collect()", Ty::Collection)),
            ("range", [start, end]) if ascending_literals(start, end) => {
                let mut shape = WriteShape::plain();
                shape.array_or_empty = true;
                return Ok(
                    Value::new(format!("{}..={}", start.code, end.code), Ty::List)
                        .at(15)
                        .with_write_shape(shape),
                );
            }
            ("array_reverse", [list]) if list.ty == Ty::List => {
                let mut shape = if list.write_shape.proven_plain() {
                    WriteShape::plain()
                } else {
                    WriteShape::array_with_unknown_items()
                };
                shape.array_or_empty = true;
                shape.non_ascii = list.write_shape.member(None).non_ascii;
                return Ok(method_value(list, "rev", &[], Ty::List).with_write_shape(shape));
            }
            ("array_reverse", [array])
                if self.wp72()
                    && array.write_shape.proven_plain()
                    && (matches!(array.ty, Ty::Array | Ty::Map)
                        || array.write_shape.array_or_empty) =>
            {
                let mut shape = WriteShape::plain();
                shape.array_or_empty = true;
                shape.non_ascii = array.write_shape.member(None).non_ascii;
                return Ok(
                    Value::new(format!("php::array_reverse({})", array.code), Ty::Array)
                        .with_write_shape(shape),
                );
            }
            ("intdiv", [left, right]) if left.ty == Ty::Int && right.ty == Ty::Int => {
                return Ok(
                    Value::new(format!("{} / {}", left.wrap(60), right.wrap(61)), Ty::Int).at(60),
                );
            }
            ("implode" | "join", [separator, receiver]) if separator.ty == Ty::String => {
                return Ok(method_value(
                    receiver,
                    "join",
                    std::slice::from_ref(separator),
                    Ty::String,
                ));
            }
            ("implode" | "join", [receiver]) => {
                return Ok(Value::new(
                    format!("{}.join('')", receiver.wrap(90)),
                    Ty::String,
                ));
            }
            ("in_array", [needle, receiver, strict]) if strict.code == "true" => {
                return Ok(method_value(
                    receiver,
                    "contains_strict",
                    std::slice::from_ref(needle),
                    Ty::Bool,
                ));
            }
            ("in_array", [needle, receiver] | [needle, receiver, _])
                if args.len() == 2 || args[2].code == "false" =>
            {
                let needle_binding = self.fresh_binding("_oxblade_needle");
                let input_binding = self.fresh_binding("_oxblade_input");
                let item_binding = self.fresh_binding("_oxblade_item");
                return Ok(Value::new(
                    format!(
                        "(|{needle_binding}, {input_binding}| {input_binding}.contains(|{item_binding}| php::loose_eq({needle_binding}, {item_binding})))({}, {})",
                        needle.code, receiver.code,
                    ),
                    Ty::Bool,
                ));
            }
            ("data_get", [target, path] | [target, path, _])
                if self.wp72()
                    && target.write_shape.proven_plain()
                    && args
                        .get(2)
                        .is_none_or(|value| value.write_shape.proven_plain())
                    && list
                        .arguments
                        .iter()
                        .all(|arg| matches!(arg, Argument::Positional(_)))
                    && matches!(list.arguments.get(1), Some(Argument::Positional(arg))
                        if data_get_path(arg.value, path)) =>
            {
                let mut shape = if path.ty == Ty::None {
                    target.write_shape.clone()
                } else if let Some(Argument::Positional(path)) = list.arguments.get(1)
                    && let Some(path) = literal_string(ungroup(path.value))
                    && path.split('.').all(identifier)
                {
                    target
                        .write_shape
                        .project(&path.split('.').map(str::to_owned).collect::<Vec<_>>())
                } else {
                    target.write_shape.unknown_projection()
                };
                if let Some(default) = args.get(2) {
                    shape = shape.join(&default.write_shape);
                }
                return Ok(call_value("php::data_get", &args, Ty::Unknown).with_write_shape(shape));
            }
            ("array_map", [callback, receiver]) => {
                let callback = if let Some(Argument::Positional(p)) = list.arguments.first()
                    && closure_arity(p.value).is_some_and(|arity| arity <= 1)
                {
                    callback.code.clone()
                } else if let Some(helper) = match callback.code.as_str() {
                    "'ucfirst'" | "\"ucfirst\"" => Some("ucfirst"),
                    "'strtoupper'" | "\"strtoupper\"" => Some("strtoupper"),
                    "'strtolower'" | "\"strtolower\"" => Some("strtolower"),
                    _ => None,
                } {
                    let item = self.fresh_binding("_oxblade_item");
                    format!("|{item}| php::{helper}({item})")
                } else {
                    return Err(Issue(
                        "closure",
                        "map a single-array callback explicitly in the view model. Its PHP callable or arity cannot be inferred",
                    ));
                };
                return Ok(method_value(
                    receiver,
                    "map",
                    &[Value::new(callback, Ty::Callable)],
                    receiver.ty,
                ));
            }
            ("nl2br", [escaped])
                if escaped.code.starts_with("e(") && escaped.code.ends_with(')') =>
            {
                return Ok(Value::new(
                    format!("nl2br({})", &escaped.code[2..escaped.code.len() - 1]),
                    Ty::Html,
                ));
            }
            _ => {}
        }
        let (helper, ty) = match function.as_str() {
            "route" | "url" | "asset" | "vendor_asset" | "secure_url" | "secure_asset"
            | "csrf_token" | "csp_nonce" | "number_format" | "__" | "trans" | "trans_choice"
            | "e" | "class_basename" | "class_list" => (function, Ty::String),
            "round" => (function, Ty::Float),
            "now" | "date" => (function, Ty::Date),
            "filled" | "blank" | "feature" => (function, Ty::Bool),
            "csrf_field" | "method_field" | "head" => (function, Ty::Html),
            "old" | "session" | "error" | "config" | "vite" | "action" | "data_get"
            | "data_has" | "value" | "optional" | "rescue" | "once" | "dump" | "dd" => {
                (function, Ty::Unknown)
            }
            "intdiv" => {
                return Err(Issue(
                    "php-function",
                    "declare both intdiv operands as int in [types] or precompute the division. Oxblade integer division requires integer operands",
                ));
            }
            "array_sum" | "min" | "max" => {
                return Err(Issue(
                    "php-function",
                    "declare an integer element type (for example 'items[]' = 'int') in [types] or compute the aggregate in the view model. PHP comparison and numeric coercion differ from oxblade",
                ));
            }
            "in_array" => {
                return Err(Issue(
                    "php-function",
                    "make the in_array strictness flag a literal or choose the comparison in the view model. It determines the equality rules",
                ));
            }
            "array_map" => {
                return Err(Issue(
                    "closure",
                    "map multiple arrays or dynamic callbacks in the view model. PHP pads and reindexes multi-array inputs",
                ));
            }
            _ => {
                let path = format!("php::{function}");
                let ty = php_function_type(&function)
                    .filter(|_| oxblade::library::has_php_function(&path))
                    .ok_or(Issue(
                        "php-function",
                        "register and map an equivalent in [helpers] or pass the result from the view model. The converter has no supported translation for this function",
                    ))?;
                if list
                    .arguments
                    .iter()
                    .any(|arg| matches!(arg, Argument::Named(_)))
                {
                    return Err(Issue(
                        "php-function",
                        "write the arguments in their PHP positional order. Oxblade's PHP helpers do not bind PHP argument names",
                    ));
                }
                (path, ty)
            }
        };
        // Only give calls a proof when PHP's return is a scalar, or when
        // the operation only selects from already proven plain values.
        // Opaque calls and object factories (collect, optional, now,
        // Stringable, model methods, etc.) do not get a proof by default.
        let plain = helper
            .strip_prefix("php::")
            .and_then(php_function_type)
            .is_some_and(|ty| matches!(ty, Ty::String | Ty::Int | Ty::Float | Ty::Bool))
            || matches!(
                helper.as_str(),
                "asset" | "vendor_asset" | "secure_asset" | "route" | "url" | "secure_url"
            ) && !args.is_empty();
        let result = call_value(&helper, &args, ty);
        Ok(
            if matches!(helper.as_str(), "php::array_slice" | "php::array_values")
                && args
                    .first()
                    .is_some_and(|input| input.write_shape.proven_plain())
            {
                let mut shape = WriteShape::plain();
                shape.array_or_empty = true;
                shape.non_ascii = args[0].write_shape.member(None).non_ascii;
                result.with_write_shape(shape)
            } else if helper == "php::array_keys" {
                let mut shape = WriteShape::plain();
                shape.array_or_empty = true;
                result.with_write_shape(shape)
            } else if plain {
                result.prove_plain()
            } else {
                result
            },
        )
    }
}

const COLLECTION_MUTATION: Issue = Issue(
    "collection-mutation",
    "move this mutation into the view model. The PHP call changes the collection in place and may affect other references",
);

const UNPROVEN_COLLECTION_KEY: Issue = Issue(
    "collection-method",
    "compute the key operation in the view model or use literal top-level keys. Collection except may traverse a dotted path",
);

// Accept only explicit top-level keys for collection key filtering. In particular,
// PHP's except can traverse a dotted path when there is no literal match.
fn flat_keys(list: &ArgumentList<'_>, index: usize) -> bool {
    fn flat_key(e: &Expression<'_>) -> bool {
        let e = ungroup(e);
        matches!(
            e,
            Expression::Literal(Literal::Integer(_) | Literal::Null(_))
        ) || literal_string(e).is_some_and(|key| !key.contains('.'))
            || matches!(e, Expression::UnaryPrefix(u)
                if matches!(u.operator, UnaryPrefixOperator::Negation(_))
                    && matches!(ungroup(u.operand), Expression::Literal(Literal::Integer(_))))
    }
    let Some(Argument::Positional(arg)) = list.arguments.get(index) else {
        return false;
    };
    let e = ungroup(arg.value);
    let elements = match e {
        Expression::Array(array) => &array.elements,
        Expression::LegacyArray(array) => &array.elements,
        _ => return flat_key(e),
    };
    elements.iter().all(|element| match element {
        ArrayElement::Value(value) => flat_key(value.value),
        _ => false,
    })
}

// These collection calls are not safe to guess on an untyped receiver. The
// two-argument comparison rewrite above already handles its explicit selectors.
fn key_sensitive_method(method: &str) -> bool {
    matches!(
        method,
        "filter"
            | "reject"
            | "where"
            | "first_where"
            | "where_strict"
            | "where_null"
            | "where_not_null"
            | "where_in"
            | "where_in_strict"
            | "where_not_in"
            | "where_not_in_strict"
            | "where_between"
            | "where_not_between"
            | "where_instance_of"
            | "skip"
            | "skip_until"
            | "skip_while"
            | "slice"
            | "for_page"
            | "take"
            | "take_until"
            | "take_while"
            | "chunk"
            | "chunk_by"
            | "chunk_while"
            | "split"
            | "split_in"
            | "sliding"
            | "zip"
            | "keys"
            | "reverse"
            | "sort"
            | "sort_desc"
            | "sort_by"
            | "sort_by_desc"
            | "sort_keys"
            | "sort_keys_desc"
            | "sort_keys_using"
            | "sort_recursive"
            | "sort_recursive_desc"
            | "unique"
            | "unique_strict"
            | "duplicates"
            | "duplicates_strict"
            | "diff"
            | "diff_assoc"
            | "diff_keys"
            | "diff_using"
            | "diff_assoc_using"
            | "diff_keys_using"
            | "intersect"
            | "intersect_assoc"
            | "intersect_assoc_using"
            | "intersect_using"
            | "intersect_by_keys"
            | "partition"
            | "only"
            | "except"
            | "map"
            | "map_with_keys"
            | "pluck"
            | "key_by"
            | "group_by"
            | "count_by"
            | "values"
            | "merge"
            | "concat"
    )
}

// A known integer domain is necessary for the native order and equality
// operations to match PHP's default comparison mode.
fn packed_array(object: &Expression<'_>) -> bool {
    match ungroup(object) {
        Expression::Array(array) => array
            .elements
            .iter()
            .all(|e| matches!(e, ArrayElement::Value(_))),
        Expression::LegacyArray(array) => array
            .elements
            .iter()
            .all(|e| matches!(e, ArrayElement::Value(_))),
        _ => false,
    }
}

fn collection_field_items(input: Option<&Expression<'_>>, field: &str) -> Ty {
    let Some(Expression::Array(rows)) = input.map(ungroup) else {
        return Ty::Unknown;
    };
    let integer_field = |row: &ArrayElement<'_>| {
        let row = match row {
            ArrayElement::Value(row) => row.value,
            ArrayElement::KeyValue(row) => row.value,
            _ => return false,
        };
        let Expression::Array(row) = ungroup(row) else {
            return false;
        };
        if row.elements.iter().any(|entry| match entry {
            ArrayElement::Value(_) => false,
            ArrayElement::KeyValue(entry) => !matches!(
                ungroup(entry.key),
                Expression::Literal(Literal::String(_) | Literal::Integer(_))
            ),
            _ => true,
        }) {
            return false;
        }
        let selected = row.elements.iter().rev().find_map(|item| match item {
            ArrayElement::KeyValue(item) if literal_string(ungroup(item.key)) == Some(field) => {
                Some(item.value)
            }
            _ => None,
        });
        matches!(
            selected.map(ungroup),
            Some(Expression::Literal(Literal::Integer(_)))
        )
    };
    if !rows.elements.is_empty() && rows.elements.iter().all(integer_field) {
        Ty::Int
    } else {
        Ty::Unknown
    }
}

fn identity_callback(code: &str) -> bool {
    code.strip_prefix('|')
        .and_then(|code| code.split_once("| "))
        .is_some_and(|(parameter, value)| parameter == value)
}

const PHP_FUNCTIONS: &[(Ty, &[&str])] = &[
    (
        Ty::Bool,
        &[
            "boolval",
            "array_key_exists",
            "is_array",
            "is_string",
            "is_null",
            "is_numeric",
        ],
    ),
    (Ty::Int, &["intval", "strlen"]),
    (Ty::Float, &["floatval"]),
    (Ty::List, &["array_keys"]),
    (
        Ty::String,
        &[
            "strval",
            "sprintf",
            "ucfirst",
            "lcfirst",
            "ucwords",
            "strtolower",
            "strtoupper",
            "trim",
            "ltrim",
            "rtrim",
            "substr",
            "mb_substr",
            "str_replace",
            "str_ireplace",
            "str_pad",
            "str_repeat",
            "strrev",
            "strip_tags",
            "htmlspecialchars",
            "html_entity_decode",
            "urlencode",
            "rawurlencode",
            "urldecode",
            "rawurldecode",
            "base64_encode",
            "base64_decode",
            "json_encode",
            "nl2br",
        ],
    ),
    (Ty::PhpValue, &["preg_match", "json_decode", "array_search"]),
    (
        Ty::Unknown,
        &[
            "array_filter",
            "array_slice",
            "array_column",
            "array_fill",
            "explode",
            "mb_strpos",
            "substr_count",
            "mb_strlen",
            "crc32",
        ],
    ),
];

// A null segment ends the innermost lookup, but a preceding wildcard
// can still use the remaining segments to decide whether to collapse it.
// Only lower paths whose segment kinds are proved here.
fn data_get_path(source: &Expression<'_>, path: &Value) -> bool {
    if path.write_shape.proven_plain() && matches!(path.ty, Ty::String | Ty::Int | Ty::None) {
        return true;
    }
    let entries = match ungroup(source) {
        Expression::Array(array) => array.elements.nodes,
        Expression::LegacyArray(array) => array.elements.nodes,
        _ => return false,
    };
    path.write_shape.proven_plain()
        && entries.iter().all(|entry| {
            let item = match entry {
                ArrayElement::Value(entry) => entry.value,
                ArrayElement::KeyValue(entry) => entry.value,
                _ => return false,
            };
            matches!(
                ungroup(item),
                Expression::Literal(Literal::String(_) | Literal::Integer(_))
            )
        })
}

fn php_function_type(name: &str) -> Option<Ty> {
    PHP_FUNCTIONS
        .iter()
        .find_map(|(ty, names)| names.contains(&name).then_some(*ty))
}

#[test]
fn php_function_types_match_runtime_dispatch() {
    for name in PHP_FUNCTIONS.iter().flat_map(|(_, names)| *names) {
        let path = format!("php::{name}");
        assert!(oxblade::library::has_php_function(&path), "{path}");
    }
}

fn ascending_literals(a: &Value, b: &Value) -> bool {
    a.code
        .parse::<i64>()
        .ok()
        .zip(b.code.parse::<i64>().ok())
        .is_some_and(|(a, b)| a <= b)
}

fn method_value(receiver: &Value, method: &str, args: &[Value], ty: Ty) -> Value {
    Value::new(
        format!("{}.{method}({})", receiver.wrap(90), join(args)),
        ty,
    )
}

pub(crate) fn call_value(name: &str, args: &[Value], ty: Ty) -> Value {
    Value::new(format!("{name}({})", join(args)), ty)
}

pub(crate) fn translation_arguments(name: &str, values: &mut [Value]) {
    let replacements = match name {
        "__" | "trans" | "lang" => 1,
        "trans_choice" | "choice" => 2,
        _ => return,
    };
    if let Some(value) = values.get_mut(replacements)
        && value.code == "[]"
    {
        *value = Value::new("{}", Ty::Map);
    }
}

pub(crate) fn join(args: &[Value]) -> String {
    args.iter()
        .map(|v| v.code.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn is_builtin_method(method: &str) -> bool {
    matches!(
        method,
        "map"
            | "filter"
            | "reject"
            | "where"
            | "where_in"
            | "where_not_in"
            | "where_by"
            | "first_where"
            | "first"
            | "last"
            | "get"
            | "pluck"
            | "key_by"
            | "group_by"
            | "sort"
            | "sort_by"
            | "sort_by_desc"
            | "unique"
            | "chunk"
            | "take"
            | "skip"
            | "slice"
            | "sum"
            | "avg"
            | "min"
            | "max"
            | "median"
            | "contains"
            | "contains_strict"
            | "join"
            | "implode"
            | "map_with_keys"
            | "flat_map"
            | "partition"
            | "zip"
            | "merge"
            | "push"
            | "prepend"
            | "values"
            | "keys"
            | "reverse"
            | "rev"
            | "count"
            | "to_iso8601_string"
            | "to_iso_8601_string"
            | "all"
            | "len"
            | "is_empty"
            | "is_not_empty"
            | "class"
            | "style"
            | "only"
            | "except"
            | "where_starts_with"
            | "where_doesnt_start_with"
            | "that_start_with"
            | "only_props"
            | "except_props"
            | "prepends"
            | "has"
            | "has_any"
            | "missing"
            | "any"
            | "bag"
            | "has_actual_content"
            | "to_html"
            | "format"
            | "diff_for_humans"
            | "iso_format"
            | "translated_format"
            | "to_date_string"
            | "to_iso_string"
            | "is_past"
            | "is_future"
            | "is_today"
            | "add_days"
            | "sub_days"
            | "start_of_month"
            | "links"
            | "total"
            | "current_page"
            | "last_page"
            | "first_item"
            | "last_item"
            | "on_each_side"
            | "has_pages"
            | "has_more_pages"
            | "url"
            | "per_page"
            | "to_json"
            | "count_by"
            | "where_null"
            | "where_not_null"
            | "sort_desc"
            | "sort_keys"
            | "flatten"
            | "collapse"
            | "concat"
            | "reduce"
            | "when"
            | "unless"
            | "every"
            | "chunk_while"
            | "duplicates"
            | "pull"
            | "forget"
            | "replace"
            | "items"
            | "appends"
            | "with_query_string"
            | "path"
            | "limit"
            | "ucfirst"
            | "starts_with"
            | "ends_with"
            | "to_lowercase"
            | "to_uppercase"
            | "add_month"
            | "add_months"
            | "add_week"
            | "add_weeks"
            | "sub_month"
            | "sub_months"
            | "sub_week"
            | "sub_weeks"
            | "year"
            | "month"
            | "day"
    )
}

/// Keep the action and original PHP together in the executable TODO.
pub(crate) fn fallback_expr(raw: &str, issue: &Issue, quote: char) -> String {
    let message = format!("{}: {}\n{}", issue.0, issue.1, raw.trim());
    format!("todo({})", string(&message, quote))
}
