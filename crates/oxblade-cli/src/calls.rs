//! Built-in PHP and Laravel call translations.

use mago_syntax::cst::*;

use crate::php::{
    IO, Issue, Result, Translator, Ty, UNSUPPORTED, Value, closure_arity, direct, identifier,
    literal_items, literal_string, member_name, name, string,
};

impl Translator<'_> {
    pub(crate) fn arguments(&mut self, list: &ArgumentList<'_>) -> Result<Vec<Value>> {
        list.arguments
            .iter()
            .map(|arg| match arg {
                Argument::Positional(p) if p.ellipsis.is_none() => self.expr(p.value),
                Argument::Named(n) => {
                    let v = self.expr(n.value)?;
                    Ok(Value::new(
                        format!("{}: {}", self.raw(&n.name), v.code),
                        Ty::Unknown,
                    ))
                }
                _ => Err(Issue(
                    "php-raw",
                    "write explicit positional or named arguments or call a helper. PHP unpacking can determine argument names and arity at runtime",
                )),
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
                    if self.variables.get(&callable) == Some(&Ty::Callable) {
                        return Ok(call_value(
                            &callable,
                            &self.arguments(&f.argument_list)?,
                            Ty::Unknown,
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
        let receiver = self.expr(object)?;
        let normal = name(original);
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
        let collection = matches!(receiver.ty, Ty::Collection | Ty::OptionalCollection);
        if receiver.ty == Ty::Unknown
            && (matches!(normal.as_str(), "appends" | "on_each_side")
                || (normal == "fragment" && !args.is_empty()))
        {
            return Err(IO);
        }
        if collection
            && matches!(
                normal.as_str(),
                "pop" | "shift" | "pull" | "splice" | "get_or_put" | "offset_set" | "offset_unset"
            )
        {
            return Err(Issue(
                "collection-mutation",
                "move this mutation into the view model. PHP changes the collection in place and the call does not return the replacement collection",
            ));
        }
        if collection && arrow == "." && normal == "filter" {
            let code = match list.arguments.as_slice() {
                [] => format!("php::array_filter({})", receiver.code),
                [Argument::Positional(p)]
                    if matches!(p.value, Expression::Literal(Literal::Null(_))) =>
                {
                    format!("php::array_filter({})", receiver.code)
                }
                [Argument::Positional(p)]
                    if closure_arity(p.value).is_some_and(|arity| arity <= 1) =>
                {
                    format!("php::array_filter({}, {})", receiver.code, join(&args))
                }
                _ => {
                    return Err(Issue(
                        "collection-keys",
                        "prepare the filtered collection in the view model. This callback cannot use the key-preserving PHP filter",
                    ));
                }
            };
            return Ok(self.typed(code, Ty::Collection));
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
            _ if collection && returns_collection(method) => Ty::Collection,
            "all" | "to_array" | "json_serialize" | "reduce_spread" | "mode" if collection => {
                Ty::List
            }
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
        let receiver = if normal == "implode" && args.len() == 2 {
            let field = args.remove(0);
            let projection = if field.code.starts_with('|') {
                "map"
            } else {
                "pluck"
            };
            format!("{}{arrow}{projection}({})", receiver.wrap(90), field.code)
        } else if collection
            && arrow == "."
            && matches!(
                method,
                "sort" | "sort_desc" | "sort_by" | "sort_by_desc" | "rev"
            )
        {
            // Oxblade reindexes lists in these operations. A keyed receiver
            // keeps Laravel's indices, even when those indices are reordered.
            let item = self.fresh_binding("_oxblade_item");
            let key = self.fresh_binding("_oxblade_key");
            format!(
                "{}.map_with_keys(|{item}, {key}| ({{ [{key}]: {item} }}))",
                receiver.wrap(90)
            )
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
        let mut code = format!("{prefix}{receiver}{arrow}{method}({})", join(&args));
        if collection && method == "keys" {
            // Oxblade maps store keys as strings; PHP preserves integer keys.
            let k = self.fresh_binding("_oxblade_key");
            code.push_str(&format!(
                "{arrow}map(|{k}| if php::strval({k}) == php::strval(php::intval({k})) {{ php::intval({k}) }} else {{ {k} }})"
            ));
        }
        let ty = if arrow == "?." { ty.nullable() } else { ty };
        Ok(self.typed(code, ty).at(if negated { 80 } else { 100 }))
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
        Ok(Some(Value::new(value, ty)))
    }

    fn function(&mut self, raw: &str, list: &ArgumentList<'_>) -> Result<Value> {
        if let Some(mapped) = Self::mapped(&self.config.helpers, raw) {
            return Ok(call_value(mapped, &self.arguments(list)?, Ty::Unknown));
        }
        let function = raw.trim_start_matches('\\').to_ascii_lowercase();
        match function.as_str() {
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
        let args = self.arguments(list)?;
        let a = args.first();
        let method = match function.as_str() {
            "count" | "sizeof" if args.len() == 1 => Some(("len", Ty::Int)),
            "strlen" if args.len() == 1 && a.is_some_and(|v| v.ty == Ty::String) => {
                Some(("len", Ty::Int))
            }
            "array_keys" if args.len() == 1 => Some(("keys", Ty::List)),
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
            ("collect", []) => return Ok(Value::new("[]", Ty::Collection)),
            ("range", [start, end]) if ascending_literals(start, end) => {
                return Ok(Value::new(format!("{}..={}", start.code, end.code), Ty::List).at(15));
            }
            ("array_reverse", [list]) if list.ty == Ty::List => {
                return Ok(method_value(list, "rev", &[], Ty::List));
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
        Ok(call_value(&helper, &args, ty))
    }
}

// These Laravel methods return another collection, not an array or a selected
// value. The renderer uses the same list/map types for both representations.
fn returns_collection(method: &str) -> bool {
    matches!(
        method,
        "filter"
            | "reject"
            | "where"
            | "where_by"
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
            | "partition"
            | "ensure"
            | "diff"
            | "diff_using"
            | "diff_assoc"
            | "diff_assoc_using"
            | "diff_keys"
            | "diff_keys_using"
            | "intersect"
            | "intersect_using"
            | "intersect_assoc"
            | "intersect_assoc_using"
            | "intersect_by_keys"
            | "collect"
            | "to_base"
            | "map"
            | "transform"
            | "map_spread"
            | "map_to_dictionary"
            | "map_to_groups"
            | "map_with_keys"
            | "flat_map"
            | "pluck"
            | "key_by"
            | "group_by"
            | "count_by"
            | "keys"
            | "values"
            | "divide"
            | "flip"
            | "select"
            | "rev"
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
            | "chunk"
            | "chunk_while"
            | "split"
            | "split_in"
            | "sliding"
            | "take"
            | "take_until"
            | "take_while"
            | "skip"
            | "skip_until"
            | "skip_while"
            | "slice"
            | "for_page"
            | "nth"
            | "flatten"
            | "collapse"
            | "collapse_with_keys"
            | "dot"
            | "undot"
            | "zip"
            | "cross_join"
            | "push"
            | "add"
            | "unshift"
            | "prepend"
            | "put"
            | "forget"
            | "merge"
            | "merge_recursive"
            | "replace"
            | "replace_recursive"
            | "concat"
            | "union"
            | "combine"
            | "multiply"
            | "pad"
            | "prepend_keys_with"
            | "only"
            | "except"
            | "only_values"
            | "except_values"
    )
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
    (Ty::PhpValue, &["preg_match", "json_decode"]),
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
