//! Built-in PHP and Laravel call translations.

use mago_syntax::cst::*;

use crate::php::{
    IO, Issue, Result, Translator, Ty, UNSUPPORTED, Value, direct, identifier, literal_string,
    member_name, name, string,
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
                    "PHP argument unpacking requires a manual port",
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
                        return Ok(call_value(
                            path,
                            &self.arguments(&f.argument_list)?,
                            Ty::Unknown,
                        ));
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
                        "map the PHP callable to an oxblade helper",
                    ));
                }
                self.function(self.raw(f.function), &f.argument_list)
            }
            Call::Method(m) => {
                self.method(m.object, member_name(&m.method)?, &m.argument_list, ".")
            }
            Call::NullSafeMethod(m) => {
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
                                    "Carbon factory has no mapped date helper",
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
                                "share the auth result through the rendering context",
                            ));
                        }
                        if leaf == "Request" {
                            return Err(Issue(
                                "request",
                                "share the request value through the rendering context",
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
                            "PHP class or static call needs an app mapping",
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
            return Ok(call_value(mapped, &args, Ty::Unknown));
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
        if normal == "where"
            && arrow == "."
            && let [key, needle] = &args[..]
        {
            return Ok(Value::new(
                format!(
                    "{}.where_by(|_item| php::loose_eq(data_get(_item, {}), {}))",
                    receiver.wrap(90),
                    key.code,
                    needle.code
                ),
                Ty::Unknown,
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
            "join" | "implode" | "to_json" | "format" | "translated_format" | "iso_format"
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
        } else if matches!(
            method,
            "format"
                | "translated_format"
                | "iso_format"
                | "diff_for_humans"
                | "to_date_string"
                | "to_iso_string"
        ) && receiver.ty == Ty::Unknown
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
        Ok(self
            .typed(
                format!("{prefix}{receiver}{arrow}{method}({})", join(&args)),
                if arrow == "?." { Ty::Unknown } else { ty },
            )
            .at(if negated { 80 } else { 100 }))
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
                    "share the request value through the rendering context",
                ));
            }
            "auth" => {
                return Err(Issue(
                    "auth",
                    "share the auth result through the rendering context",
                ));
            }
            "view" => {
                return Err(Issue(
                    "composer",
                    "move view construction out of the template",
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
                    "map the service to an injected view value",
                ));
            }
            _ => {}
        }
        let args = self.arguments(list)?;
        let a = args.first();
        let method = match function.as_str() {
            "count" | "sizeof" => Some(("len", Ty::Int)),
            "strlen" => Some(("len", Ty::Int)),
            "array_keys" if args.len() == 1 => Some(("keys", Ty::List)),
            "array_values" => Some(("values", Ty::List)),
            "array_sum" if a.is_some_and(|v| v.ty == Ty::List) => Some(("sum", Ty::Unknown)),
            "max" | "min" if args.len() == 1 && a.is_some_and(|v| v.ty == Ty::List) => {
                Some((function.as_str(), Ty::Unknown))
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
            ("collect", [v]) => return Ok(Value::new(v.wrap(90), v.ty)),
            ("collect", []) => return Ok(Value::new("[]", Ty::List)),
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
            ("array_map", [callback, receiver])
                if callback.code.starts_with('|') && receiver.ty == Ty::List =>
            {
                return Ok(method_value(
                    receiver,
                    "map",
                    std::slice::from_ref(callback),
                    Ty::List,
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
            "boolval" | "in_array" | "array_key_exists" | "key_exists" | "is_array"
            | "is_string" | "is_bool" | "is_int" | "is_integer" | "is_float" | "is_double"
            | "is_null" | "is_numeric" | "is_scalar" | "is_countable" | "is_iterable" => {
                (format!("php::{function}"), Ty::Bool)
            }
            "intval" | "intdiv" => (format!("php::{function}"), Ty::Int),
            "strpos" | "strrpos" | "mb_strpos" | "strcmp" | "strcasecmp" | "substr_count"
            | "mb_strlen" | "ord" | "crc32" => (format!("php::{function}"), Ty::Unknown),
            "floatval" | "doubleval" | "floor" | "ceil" | "sqrt" | "log" | "log10" | "exp"
            | "fmod" => (format!("php::{function}"), Ty::Float),
            "strval" | "sprintf" | "ucfirst" | "lcfirst" | "ucwords" | "strtolower"
            | "strtoupper" | "trim" | "ltrim" | "rtrim" | "substr" | "mb_substr"
            | "str_replace" | "str_ireplace" | "str_pad" | "str_repeat" | "strrev"
            | "strip_tags" | "htmlspecialchars" | "html_entity_decode" | "urlencode"
            | "rawurlencode" | "urldecode" | "rawurldecode" | "base64_encode" | "base64_decode"
            | "json_encode" | "nl2br" => (format!("php::{function}"), Ty::String),
            "array_filter"
            | "array_map"
            | "array_slice"
            | "array_chunk"
            | "array_merge"
            | "array_merge_recursive"
            | "array_combine"
            | "array_column"
            | "array_diff"
            | "array_intersect"
            | "array_unique"
            | "array_reverse"
            | "array_flip"
            | "array_fill"
            | "array_pad"
            | "array_search"
            | "array_sum"
            | "array_product"
            | "array_reduce"
            | "array_replace"
            | "array_replace_recursive"
            | "range"
            | "explode"
            | "preg_split"
            | "preg_replace"
            | "preg_match"
            | "json_decode"
            | "min"
            | "max"
            | "abs"
            | "pow" => (format!("php::{function}"), Ty::Unknown),
            _ => return Err(Issue("php-function", "PHP function needs an app mapping")),
        };
        Ok(call_value(&helper, &args, ty))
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

pub(crate) fn fallback_expr(raw: &str, quote: char) -> String {
    format!("todo({})", string(raw.trim(), quote))
}
