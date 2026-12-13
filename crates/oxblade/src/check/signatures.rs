use super::expressions::{operand, string};
use super::types::{Environment, Ty, union};
use super::{Placeholder, Run, Signature};
use crate::ast::{CallArgs, Expr, ExprKind, Literal};
use crate::shape::TypeDesc;
use crate::span::Span;
use std::collections::BTreeSet;

struct Builtin {
    required: usize,
    parameters: Vec<Ty>,
    variadic: Option<Ty>,
    returns: Ty,
}

impl Builtin {
    fn new(required: usize, parameters: Vec<Ty>, returns: Ty) -> Self {
        Self {
            required,
            parameters,
            variadic: None,
            returns,
        }
    }

    fn with_rest(mut self, parameter: Ty) -> Self {
        self.variadic = Some(parameter);
        self
    }
}

fn number() -> Ty {
    Ty::Union(vec![Ty::Int, Ty::Float])
}
fn keys() -> Ty {
    Ty::Union(vec![Ty::String, Ty::list(Ty::String)])
}
fn attribute_keys() -> Ty {
    Ty::Union(vec![
        Ty::String,
        Ty::list(Ty::String),
        Ty::map(Ty::String, Ty::String),
    ])
}
fn list_or_map() -> Ty {
    Ty::Union(vec![Ty::list(Ty::Any), Ty::map(Ty::String, Ty::Any)])
}

fn attribute_data() -> Ty {
    Ty::Union(vec![
        Ty::list(Ty::Any),
        Ty::map(Ty::Union(vec![Ty::Int, Ty::String]), Ty::Any),
    ])
}

fn scalar_or_array(item: Ty) -> Ty {
    Ty::Union(vec![
        item.clone(),
        Ty::list(item.clone()),
        Ty::map(Ty::Any, item),
    ])
}

#[cfg(feature = "format")]
fn nullable_scalar_or_array(item: Ty) -> Ty {
    Ty::Union(vec![
        item.clone(),
        Ty::list(item.clone().optional()),
        Ty::map(Ty::Any, item.optional()),
    ])
    .optional()
}

fn helper(name: &str) -> Option<Builtin> {
    use Ty::*;
    let a = Builtin::new;
    #[cfg(feature = "format")]
    if let Some(method) = name.strip_prefix("str::") {
        let text_or_list = || Union(vec![String, Ty::list(String)]);
        return Some(match method {
            "replace" | "replace_with" | "replace_many" => a(
                3,
                vec![text_or_list(), text_or_list(), String, Bool],
                String,
            ),
            "replace_first" | "replace_last" | "replace_start" | "replace_end" => {
                a(3, vec![String, String, String], String)
            }
            "replace_array" => a(3, vec![String, Ty::list(String.optional()), String], String),
            "remove" | "remove_with" => a(2, vec![keys(), String, Bool], String),
            "swap" => a(2, vec![Ty::map(String, String), String], String),
            "substr_replace" | "substr_replace_values" => a(
                2,
                vec![
                    nullable_scalar_or_array(String),
                    nullable_scalar_or_array(String),
                    nullable_scalar_or_array(Int),
                    nullable_scalar_or_array(Int),
                ],
                Any,
            ),
            "replace_matches" => a(3, vec![keys(), Any, String, Int], String),
            "match" | "match_first" => a(2, vec![String, String], String),
            "match_all" => a(2, vec![String, String], Ty::list(String)),
            "is_match" => a(2, vec![keys(), String], Bool),
            "is" => a(2, vec![keys(), String, Bool], Bool),
            "parse_callback" => a(
                1,
                vec![String, String.optional()],
                Tuple(vec![String, String.optional()]),
            ),
            "random" => a(0, vec![Int], String),
            "password" => a(0, vec![Int, Bool, Bool, Bool, Bool], String),
            "uuid" | "ordered_uuid" => a(0, vec![], String),
            "uuid7" | "ulid" => a(0, vec![Date.optional()], String),
            "flush_cache" => a(0, vec![], Null),
            _ if native_string_only(method) || method == "to_string" => return None,
            _ => {
                let mut signature = string_method(method)?;
                signature.required += 1;
                signature.parameters.insert(0, String);
                signature
            }
        });
    }
    #[cfg(feature = "format")]
    if let Some(method) = name.strip_prefix("number::") {
        return Some(match method {
            "parse" | "parse_with" => a(1, vec![String, Int, Int], Union(vec![Int, Float, Bool])),
            "parse_int" => a(1, vec![String], Union(vec![Int, Bool])),
            "parse_float" => a(1, vec![String], Union(vec![Float, Bool])),
            "trim" => a(1, vec![number()], number()),
            "clamp" => a(3, vec![number(), number(), number()], number()),
            "pairs" | "pairs_with" => a(
                2,
                vec![number(), number(), number(), number()],
                Ty::list(Ty::list(number())),
            ),
            _ => {
                let mut signature = number_method(method)?;
                signature.required += 1;
                signature.parameters.insert(0, number());
                signature
            }
        });
    }
    if let Some(name) = name.strip_prefix("arr::") {
        let (min, max) = crate::collections::array_arity(name)?;
        return Some(if max == usize::MAX {
            a(min, Vec::new(), Any).with_rest(Any)
        } else {
            a(min, vec![Any; max], Any)
        });
    }
    Some(match name {
        "Some" => a(1, vec![Any], Any.optional()),
        "isset" | "filled" | "blank" | "empty" => a(1, vec![Any], Bool),
        "csrf_field" => a(0, vec![], Html),
        "csrf_token" => a(0, vec![], String),
        "old" | "session" | "context" => a(1, vec![String, Any], Any),
        "format" => a(1, vec![String], String).with_rest(Any),
        "collect" | "collection::make" => a(0, vec![Any], list_or_map()),
        "collection::wrap" => a(1, vec![Any], list_or_map()),
        "collection::unwrap" => a(1, vec![Any], Any),
        "collection::empty" => a(0, vec![], Ty::list(Infer)),
        "collection::range" => a(2, vec![Int, Int, Int], Ty::list(Int)),
        "collection::times" => a(1, vec![Int, Any], Ty::list(Any)),
        "collection::from_json" => a(1, vec![String], list_or_map()),
        #[cfg(feature = "format")]
        "date" => a(1, vec![Union(vec![String, Date])], Date),
        #[cfg(feature = "format")]
        "now" => a(0, vec![], Date),
        "json" | "js" => a(1, vec![Any, Any, Int], Html),
        "e" => a(1, vec![Any], Html),
        "nl2br" => a(1, vec![String], Html),
        #[cfg(feature = "format")]
        "number_format" | "php::number_format" | "php::number_format_with" => a(
            1,
            vec![number(), Int, String.optional(), String.optional()],
            String,
        ),
        #[cfg(feature = "format")]
        "round" | "php::round" => a(1, vec![number(), Int], Float),
        "__" | "trans" => a(
            1,
            vec![String, Ty::map(String, Any), String.optional()],
            Translation,
        ),
        "trans_choice" => a(
            2,
            vec![String, number(), Ty::map(String, Any), String.optional()],
            String,
        ),
        #[cfg(feature = "format")]
        "php::echo" | "php::strval" => a(1, vec![Any], String),
        #[cfg(feature = "format")]
        "php::boolval" => a(1, vec![Any], Bool),
        #[cfg(feature = "format")]
        "php::numeric_bound" => a(1, vec![Any], Union(vec![Int, String])),
        #[cfg(feature = "format")]
        "php::numeric_cmp" | "php::spaceship" => a(2, vec![Any, Any], Int),
        #[cfg(feature = "format")]
        "php::pos" | "php::neg" | "php::abs" => a(1, vec![Any], number()),
        #[cfg(feature = "format")]
        "php::add" | "php::sub" | "php::mul" | "php::div" => a(2, vec![Any, Any], number()),
        #[cfg(feature = "format")]
        "php::rem" => a(2, vec![Any, Any], Int),
        #[cfg(feature = "format")]
        "php::rel" => a(3, vec![String, Any, Any], Bool),
        #[cfg(feature = "format")]
        "php::descending_range" => a(2, vec![Int, Union(vec![Int, String])], Range),
        #[cfg(feature = "format")]
        "php::array_search" => a(2, vec![Any, Any, Any], Union(vec![Int, String, Bool])),
        #[cfg(feature = "format")]
        "php::intval" => a(1, vec![Any], Int),
        #[cfg(feature = "format")]
        "php::floatval" => a(1, vec![Any], Float),
        #[cfg(feature = "format")]
        "php::loose_eq" => a(2, vec![Any, Any], Bool),
        #[cfg(feature = "format")]
        "php::sprintf" | "sprintf" => a(1, vec![String], String).with_rest(Any),
        #[cfg(feature = "format")]
        "php::sprintf_bytes" => a(1, vec![String], Ty::list(Int)).with_rest(Any),
        #[cfg(feature = "format")]
        "php::json_encode" => a(1, vec![Any, Any], String),
        #[cfg(feature = "format")]
        "php::ucfirst" | "php::lcfirst" | "php::strtolower" | "php::strtoupper" => {
            a(1, vec![String], String)
        }
        #[cfg(feature = "format")]
        "php::ucwords" | "php::ucwords_with" => a(1, vec![String, String], String),
        #[cfg(feature = "format")]
        "php::is_array" | "php::is_string" | "php::is_null" | "php::is_numeric" => {
            a(1, vec![Any], Bool)
        }
        #[cfg(feature = "format")]
        "php::data_get" => a(2, vec![Any, Any, Any.optional()], Any),
        #[cfg(feature = "format")]
        "php::offset_get" | "php::offset_coalesce" | "php::destructure_get" => {
            a(2, vec![Any, Any], Any)
        }
        #[cfg(feature = "format")]
        "php::array_set" | "php::array_append" => a(3, vec![Any, Any, Any], Any),
        #[cfg(feature = "format")]
        "php::collect" | "php::collection_wrap" => a(0, vec![Any], Any),
        #[cfg(feature = "format")]
        "php::collection_empty" => a(0, vec![], Any),
        #[cfg(feature = "format")]
        "php::inc" | "php::dec" => a(1, vec![Any], Any),
        #[cfg(feature = "format")]
        "php::offset_isset" | "php::offset_empty" => a(2, vec![Any, Any], Bool),
        #[cfg(feature = "format")]
        "php::array_key_exists" => a(2, vec![Any, Any], Bool),
        #[cfg(feature = "format")]
        "php::array_slice" => a(2, vec![Any, Any, Any, Any], Any),
        #[cfg(feature = "format")]
        "php::array_key" => a(1, vec![Any], Any),
        #[cfg(feature = "format")]
        "php::collection_join" | "php::collection_implode" | "php::collection_pluck" => {
            a(2, vec![Any, Any, Any], Any)
        }
        #[cfg(feature = "format")]
        "php::array_keys" => a(1, vec![Any], Ty::list(Any)),
        #[cfg(feature = "format")]
        "php::array_reverse" => a(1, vec![Any], Any),
        #[cfg(feature = "format")]
        "php::collection_chunk" => a(2, vec![Any, Any, Any], Ty::list(Any)),
        #[cfg(feature = "format")]
        "php::collection_entries" => a(1, vec![Any], Ty::list(Tuple(vec![Any, Any]))),
        #[cfg(feature = "format")]
        "php::array_fill" => a(3, vec![Any, Any, Any], Any),
        #[cfg(feature = "format")]
        "php::array_column" => a(2, vec![Any, Any, Any], Any),
        #[cfg(feature = "format")]
        "php::json_decode" => a(1, vec![Any, Any, Any, Any], Any),
        #[cfg(feature = "format")]
        "php::preg_match" => a(2, vec![Any, Any], Union(vec![Int, Bool])),
        #[cfg(feature = "format")]
        "php::array_filter" => a(1, vec![Any, Any], Any),
        #[cfg(feature = "format")]
        "php::array_values" => a(1, vec![Any], Ty::list(Any)),
        #[cfg(feature = "format")]
        "php::addslashes" | "php::stripslashes" | "php::quotemeta" | "php::strrev"
        | "php::bin2hex" | "php::urlencode" | "php::urldecode" | "php::rawurlencode"
        | "php::rawurldecode" | "php::base64_encode" | "php::mb_strtoupper"
        | "php::mb_strtolower" => a(1, vec![String], String),
        #[cfg(feature = "format")]
        "php::base64_decode" | "php::base64_decode_with" => {
            a(1, vec![String, Bool], Union(vec![String, Bool]))
        }
        #[cfg(feature = "format")]
        "php::nl2br" | "php::nl2br_with" => a(1, vec![String, Bool], String),
        #[cfg(feature = "format")]
        "php::e" | "php::e_with" => a(1, vec![Any, Bool], String),
        #[cfg(feature = "format")]
        "php::str_pad" | "php::str_pad_with" | "php::mb_str_pad" | "php::mb_str_pad_with" => {
            a(2, vec![String, Int, String, Int], String)
        }
        #[cfg(feature = "format")]
        "php::wordwrap" | "php::wordwrap_with" => a(1, vec![String, Int, String, Bool], String),
        #[cfg(feature = "format")]
        "php::str_repeat" => a(2, vec![String, Int], String),
        #[cfg(feature = "format")]
        "php::trim" | "php::trim_with" | "php::ltrim" | "php::ltrim_with" | "php::rtrim"
        | "php::rtrim_with" => a(1, vec![String, String.optional()], String),
        #[cfg(feature = "format")]
        "php::strlen" => a(1, vec![Any], Int),
        #[cfg(feature = "format")]
        "php::mb_strlen" => a(1, vec![String, String.optional()], Int),
        #[cfg(feature = "format")]
        "php::mb_strwidth" | "php::crc32" => a(1, vec![String], Int),
        #[cfg(feature = "format")]
        "php::str_word_count" => a(
            1,
            vec![
                String,
                Union(vec![Int, String]).optional(),
                String.optional(),
            ],
            Int,
        ),
        #[cfg(feature = "format")]
        "php::mb_strpos" => a(
            2,
            vec![String, String, Int, String.optional()],
            Union(vec![Int, Bool]),
        ),
        #[cfg(feature = "format")]
        "php::substr_count" => a(2, vec![String, String, Int, Int.optional()], Int),
        #[cfg(feature = "format")]
        "php::substr" | "php::mb_substr" => a(2, vec![String, Int, Int.optional()], String),
        #[cfg(feature = "format")]
        "php::mb_strimwidth" => a(3, vec![String, Int, Int, String], String),
        #[cfg(feature = "format")]
        "php::mb_str_split" => a(1, vec![String, Int], Ty::list(String)),
        #[cfg(feature = "format")]
        "php::explode" => a(2, vec![String, String, Int], Ty::list(String)),
        #[cfg(feature = "format")]
        "php::implode" => a(1, vec![Any, Any], String),
        #[cfg(feature = "format")]
        "php::http_build_query" | "php::http_build_query_with" => {
            a(1, vec![Any, String, String.optional(), Int], String)
        }
        #[cfg(feature = "format")]
        "php::strtr" => a(2, vec![String, Any], String),
        #[cfg(feature = "format")]
        "php::str_replace" | "php::str_ireplace" => a(3, vec![Any, Any, Any], Any),
        #[cfg(feature = "format")]
        "php::strip_tags" => a(1, vec![String, keys().optional()], String),
        #[cfg(feature = "format")]
        "php::htmlspecialchars"
        | "php::htmlspecialchars_with"
        | "php::htmlentities"
        | "php::htmlentities_with" => a(
            1,
            vec![String, Int, Union(vec![String, Bool]).optional(), Bool],
            String,
        ),
        #[cfg(feature = "format")]
        "php::htmlspecialchars_decode" | "php::htmlspecialchars_decode_with" => {
            a(1, vec![String, Int], String)
        }
        #[cfg(feature = "format")]
        "php::html_entity_decode" | "php::html_entity_decode_with" => {
            a(1, vec![String, Int, String.optional()], String)
        }

        _ => return adapter_helper(name),
    })
}

macro_rules! adapter_helpers {
    ($($($name:literal)|+ => $signature:expr,)+) => {
        pub(super) const ADAPTER_HELPERS: &[&str] = &[$($($name,)+)+];

        fn adapter_helper(name: &str) -> Option<Builtin> {
            Some(match name {
                $($($name)|+ => $signature,)+
                _ => return None,
            })
        }
    };
}

use Ty::{Any, Attributes, Bool, Html, Slot, String as TextString, Union};

adapter_helpers! {
    "route" | "action" => Builtin::new(1, vec![TextString, Any, Bool], TextString),
    "secure_url" => Builtin::new(1, vec![TextString, url_segments()], TextString),
    "auth" => Builtin::new(0, vec![TextString], Ty::Service("authentication snapshot".into())),
    "@auth" => Builtin::new(0, vec![TextString], Bool),
    "@can" => Builtin::new(1, vec![TextString, Any], Bool),
    "url" | "asset" => Builtin::new(1, vec![TextString], TextString),
    "vendor_asset" => Builtin::new(2, vec![TextString, TextString], TextString),
    "vite" => Builtin::new(0, vec![keys()], Html).with_rest(TextString),
    "@vite" => Builtin::new(1, vec![keys(), TextString.optional()], Html),
    "head" | "vite_react_refresh" => Builtin::new(0, vec![], Html),
    "csp_nonce" => Builtin::new(0, vec![], TextString.optional()),
    "route_is" | "feature" => Builtin::new(1, vec![TextString], Bool),
    "config" => Builtin::new(1, vec![TextString], Any),
    "error" => Builtin::new(1, vec![TextString, TextString], TextString.optional()),
    "mail::parse_markdown" => Builtin::new(1, vec![Union(vec![Html, Slot, Attributes])], Html),
    "mail::strip_tags" => Builtin::new(1, vec![Any], Union(vec![TextString, Html])),
    "old" => Builtin::new(1, vec![TextString, Any], Any),
    "csrf_token" => Builtin::new(0, vec![], TextString),
}

fn url_segments() -> Ty {
    let scalar = Ty::Union(vec![Ty::Text, Ty::Bool]);
    Ty::Union(vec![
        scalar.clone(),
        Ty::list(scalar.clone()),
        Ty::map(Ty::String, scalar),
    ])
}

fn registered_precedes_builtin(name: &str) -> bool {
    ADAPTER_HELPERS.contains(&name)
        || matches!(
            name,
            "csrf_field" | "session" | "context" | "__" | "trans" | "trans_choice"
        )
}

#[cfg(feature = "format")]
fn native_string_only(name: &str) -> bool {
    matches!(
        name,
        "len"
            | "is_empty"
            | "is_not_empty"
            | "to_ascii_uppercase"
            | "to_ascii_lowercase"
            | "to_lowercase"
            | "to_uppercase"
            | "trim_start"
            | "trim_end"
            | "split"
            | "split_once"
            | "cmp"
    )
}

fn string_result_without_arg(name: &str) -> bool {
    matches!(
        name,
        "deduplicate" | "deduplicate_with" | "ucwords" | "ucwords_with"
    )
}

#[cfg(feature = "format")]
fn string_method(name: &str) -> Option<Builtin> {
    use Ty::*;
    let a = Builtin::new;
    Some(match name {
        "len" => a(0, vec![], Int),
        "trim_start" | "trim_end" => a(0, vec![], String),
        "length" => a(0, vec![String.optional()], Int),
        "word_count" | "word_count_with" => a(0, vec![String], Int),
        "is_empty" | "is_not_empty" | "is_ascii" => a(0, vec![], Bool),
        "starts_with" | "ends_with" | "doesnt_start_with" | "doesnt_end_with" => {
            a(1, vec![keys()], Bool)
        }
        "contains" | "contains_any" | "doesnt_contain" | "is" => a(1, vec![keys(), Bool], Bool),
        "contains_all" => a(1, vec![Ty::list(String), Bool], Bool),
        "is_json" | "is_ulid" => a(0, vec![], Bool),
        "is_url" => a(0, vec![Ty::list(String).optional()], Bool),
        "is_uuid" => a(0, vec![Union(vec![String, Int]).optional()], Bool),
        "to_ascii_uppercase" | "to_ascii_lowercase" | "to_lowercase" | "to_uppercase" | "upper"
        | "lower" | "title" | "headline" | "ucfirst" | "lcfirst" | "camel" | "kebab"
        | "to_base64" | "apa" | "squish" | "numbers" | "reverse" | "singular" | "pluralize"
        | "to_string" => a(0, vec![], String),
        "trim" | "trim_with" | "ltrim" | "ltrim_with" | "rtrim" | "rtrim_with"
        | "transliterate" | "transliterate_with" => a(0, vec![String.optional()], String),
        "snake_with" | "snake" | "ascii" | "ascii_with" => a(0, vec![String], String),
        "ucwords" | "ucwords_with" => a(0, vec![String.optional()], String.optional()),
        "deduplicate" | "deduplicate_with" => a(0, vec![keys()], String.optional()),
        "studly" | "studly_with" | "pascal" | "pascal_with" | "initials" | "initials_with" => {
            a(0, vec![Bool], String)
        }
        "convert_case" | "convert_case_with" => a(0, vec![Int], String),
        "from_base64" | "from_base64_with" => a(0, vec![Bool], Union(vec![Bool, String])),
        "after" | "after_last" | "before" | "before_last" | "start" | "finish" => {
            a(1, vec![String], String)
        }
        "chop_start" | "chop_end" => a(1, vec![keys()], String),
        "replace" | "replace_with" | "replace_many" => a(2, vec![keys(), keys(), Bool], String),
        "replace_first" | "replace_last" | "replace_start" | "replace_end" | "between"
        | "between_first" => a(2, vec![String, String], String),
        "wrap" | "unwrap" => a(1, vec![String, String.optional()], String),
        "replace_array" => a(2, vec![String, Ty::list(String.optional())], String),
        "swap" => a(1, vec![Ty::map(String, String)], String),
        "remove" | "remove_with" => a(1, vec![keys(), Bool], String),
        "append" | "prepend" => a(0, vec![], String).with_rest(Union(vec![String, Int, Float])),
        "limit" | "limit_with" => a(0, vec![Int, String, Bool], String),
        "words" | "words_with" => a(0, vec![Int, String], String),
        "plural" | "plural_studly" | "plural_pascal" => a(0, vec![number()], String),
        "plural_with_count" => a(1, vec![number()], String),
        "slug" | "slug_with" => a(
            0,
            vec![String, String.optional(), Ty::map(String, String)],
            String,
        ),
        "mask" | "mask_with" => a(2, vec![String, Int, Int.optional()], String),
        "pad_left" | "pad_left_with" | "pad_right" | "pad_right_with" | "pad_both"
        | "pad_both_with" => a(1, vec![Int, String], String),
        "substr" => a(1, vec![Int, Int.optional(), String.optional()], String),
        "substr_replace" | "substr_replace_values" => a(
            1,
            vec![
                nullable_scalar_or_array(String),
                Int.optional(),
                Int.optional(),
            ],
            String,
        ),
        "substr_count" => a(1, vec![String, Int, Int.optional()], Int),
        "char_at" => a(1, vec![Int], Union(vec![String, Bool])),
        "take" => a(1, vec![Int], String),
        "position" => a(
            1,
            vec![String, Int, String.optional()],
            Union(vec![Int, Bool]),
        ),
        "counted" => a(1, vec![number()], String),
        "excerpt" => a(0, vec![String, Ty::map(String, Any)], String.optional()),
        "is_match" => a(1, vec![keys()], Bool),
        "match" | "match_first" => a(1, vec![String], String),
        "match_all" => a(1, vec![String], Ty::list(String)),
        "replace_matches" => a(2, vec![keys(), Any, Int], String),
        "repeat" => a(1, vec![Int], String),
        "word_wrap" | "word_wrap_with" => a(0, vec![Int, String, Bool], String),
        "split" => a(1, vec![String], Ty::list(String)),
        "explode" => a(1, vec![String, Int], Ty::list(String)),
        "ucsplit" => a(0, vec![], Ty::list(String)),
        "split_once" => a(1, vec![String], Tuple(vec![String, String]).optional()),
        #[cfg(feature = "markdown")]
        "markdown" | "inline_markdown" => a(0, vec![Any], String),
        "cmp" => a(1, vec![String], Int),
        "transliterate_strict" => a(1, vec![Any, Any], String),
        _ => return None,
    })
}

#[cfg(not(feature = "format"))]
fn string_method(name: &str) -> Option<Builtin> {
    use Ty::*;
    let a = Builtin::new;
    Some(match name {
        "len" => a(0, vec![], Int),
        "is_empty" | "is_not_empty" => a(0, vec![], Bool),
        "to_ascii_uppercase" | "to_ascii_lowercase" | "to_lowercase" | "to_uppercase" | "trim"
        | "trim_start" | "trim_end" | "to_string" => a(0, vec![], String),
        "starts_with" | "ends_with" | "contains" => a(1, vec![String], Bool),
        "cmp" => a(1, vec![String], Int),
        "split" => a(1, vec![String], Ty::list(String)),
        "split_once" => a(1, vec![String], Tuple(vec![String, String]).optional()),
        "replace" => a(2, vec![String, String], String),
        _ => return None,
    })
}

#[cfg(feature = "format")]
fn number_method(name: &str) -> Option<Builtin> {
    use Ty::*;
    let a = Builtin::new;
    Some(match name {
        "format" | "format_with" | "percentage" | "percentage_with" => a(
            0,
            vec![Int.optional(), Int.optional(), String, Int.optional()],
            String,
        ),
        "file_size" | "file_size_with" | "abbreviate" | "abbreviate_with" => {
            a(0, vec![Int.optional(), Int.optional()], String)
        }
        "for_humans" | "for_humans_with" => {
            a(0, vec![Int.optional(), Int.optional(), Bool], String)
        }
        "currency" | "currency_with" => a(
            0,
            vec![String.optional(), Int.optional(), Int.optional(), String],
            Union(vec![String, Bool]),
        ),
        "ordinal" | "spell_ordinal" => a(0, vec![String, Int.optional()], String),
        "spell" | "spell_with" => a(
            0,
            vec![Int.optional(), Int.optional(), String, Int.optional()],
            String,
        ),
        _ => return None,
    })
}

fn fixed_method(receiver: &Ty, name: &str) -> Option<Builtin> {
    use Ty::*;
    let a = Builtin::new;
    let native_fallback = !matches!(receiver, Attributes | Errors | Paginator(_));
    if name == "to_string" && native_fallback && printable(receiver) {
        return Some(a(0, vec![], String));
    }
    if native_fallback && matches!(name, "is_some" | "is_none") {
        return Some(a(0, vec![], Bool));
    }
    if native_fallback && name == "unwrap_or" {
        return match receiver {
            Option(inner) => Some(a(1, vec![*inner.clone()], *inner.clone())),
            Null => Some(a(1, vec![Any], Any)),
            _ => Some(a(1, vec![receiver.clone()], receiver.clone())),
        };
    }
    Some(match receiver {
        String | Translation => return string_method(name),
        #[cfg(feature = "format")]
        Html if !native_string_only(name) => return string_method(name),
        Int | Float => match name {
            "abs" | "floor" | "ceil" => a(0, vec![], receiver.clone()),
            "round" => a(0, vec![], receiver.clone()),
            "min" | "max" => a(1, vec![receiver.clone()], receiver.clone()),
            "pow" => a(
                1,
                vec![if receiver == &Float { number() } else { Int }],
                receiver.clone(),
            ),
            "clamp" => a(
                2,
                vec![receiver.clone(), receiver.clone()],
                receiver.clone(),
            ),
            "cmp" => a(1, vec![receiver.clone()], Int),
            _ => {
                #[cfg(feature = "format")]
                {
                    return number_method(name);
                }
                #[cfg(not(feature = "format"))]
                {
                    return None;
                }
            }
        },
        Service(id) if id == "authentication snapshot" => match name {
            "user" | "id" => a(0, vec![], Any),
            "check" | "guest" => a(0, vec![], Bool),
            _ => return None,
        },
        Range => match name {
            "rev" => a(0, vec![], Range),
            "step_by" => a(1, vec![Int], Range),
            _ => return None,
        },
        #[cfg(feature = "format")]
        Date => return date_method(name),
        Slot => match name {
            "is_empty" | "is_not_empty" => a(0, vec![], Bool),
            "to_html" => a(0, vec![], Html),
            _ => return string_method(name),
        },
        Attributes => match name {
            "class" | "style" => a(
                1,
                vec![
                    Union(vec![
                        Text,
                        Html,
                        Bool,
                        Ty::list(Any),
                        Ty::map(Union(vec![Int, String]), Any),
                    ])
                    .optional(),
                ],
                Attributes,
            ),
            "merge" => a(0, vec![attribute_data(), Bool], Attributes),
            "set_attributes" => a(
                1,
                vec![Union(vec![Attributes, attribute_data()])],
                Attributes,
            ),
            "offset_set" => a(2, vec![String, Any], Attributes),
            "offset_unset" => a(1, vec![String], Attributes),
            "offset_get" => a(1, vec![String], Any),
            "offset_exists" => a(1, vec![String], Bool),
            "all" => a(0, vec![attribute_keys().optional()], Ty::map(String, Any)),
            "get_attributes" | "to_array" | "json_serialize" | "get_iterator" => {
                a(0, vec![], Ty::map(String, Any))
            }
            "only" | "except" => a(1, vec![attribute_keys().optional()], Attributes),
            "only_props" | "except_props" => a(
                1,
                vec![Union(vec![keys(), Ty::map(Union(vec![Int, String]), Any)])],
                Attributes,
            ),
            "where_starts_with" | "where_doesnt_start_with" | "that_start_with" => {
                a(1, vec![attribute_keys().optional()], Attributes)
            }
            "get" => a(1, vec![String, Any], Any),
            "first" => a(0, vec![Any], Any),
            "has" | "has_any" | "missing" => Builtin {
                required: 1,
                parameters: vec![attribute_keys()],
                variadic: Some(String),
                returns: Bool,
            },
            "is_empty" | "is_not_empty" => a(0, vec![], Bool),
            "prepends" => a(1, vec![Any], Service("prepended attribute".into())),
            "to_html" => a(0, vec![], Html),
            _ => return None,
        },
        Errors => match name {
            "has" => Builtin {
                required: 1,
                parameters: vec![Union(vec![String, Ty::list(String.optional())]).optional()],
                variadic: Some(String.optional()),
                returns: Bool,
            },
            "first" => a(0, vec![String.optional()], String),
            "get" => a(1, vec![String], Ty::list(String)),
            "all" => a(0, vec![], Ty::list(String)),
            "any" => a(0, vec![], Bool),
            "bag" => a(1, vec![String], Errors),
            _ => return None,
        },
        Paginator(item) => match name {
            "per_page" | "count" | "len" => a(0, vec![], Int),
            "total" | "last_page" | "current_page" | "first_item" | "last_item" => {
                a(0, vec![], Int.optional())
            }
            "has_pages" | "has_more_pages" | "on_first_page" | "on_last_page" | "is_empty"
            | "is_not_empty" => a(0, vec![], Bool),
            "links" => a(0, vec![String, Ty::map(String, Any)], Html),
            "url" => a(1, vec![Int], String.optional()),
            "next_page_url" | "previous_page_url" => a(0, vec![], String.optional()),
            "get_url_range" => a(2, vec![Int, Int], PageUrls.optional()),
            "appends" => a(
                1,
                vec![
                    Union(vec![String, Ty::list(Any), Ty::map(Any, Any)]).optional(),
                    Any,
                ],
                receiver.clone(),
            ),
            "fragment" => a(0, vec![String.optional()], String.optional()),
            "on_each_side" => a(1, vec![Int], receiver.clone()),
            "items" => a(0, vec![], Ty::list(*item.clone())),
            _ => return None,
        },
        PageUrls => match name {
            "len" => a(0, vec![], Int),
            "get" => a(1, vec![Int, Any], String.optional()),
            "contains_key" => a(1, vec![Int], Bool),
            "is_empty" | "is_not_empty" => a(0, vec![], Bool),
            "keys" => a(0, vec![], Ty::list(Int)),
            "values" => a(0, vec![], Ty::list(String)),
            _ => return None,
        },
        Union(_) => {
            let (key, item) = receiver.list_or_map()?;
            match name {
                "len" => a(0, vec![], Int),
                "is_empty" | "is_not_empty" => a(0, vec![], Bool),
                "keys" => a(0, vec![], Ty::list(key)),
                "values" => a(0, vec![], Ty::list(item)),
                _ => return None,
            }
        }
        _ => return None,
    })
}

#[cfg(feature = "format")]
fn date_method(name: &str) -> Option<Builtin> {
    use Ty::*;
    let a = Builtin::new;
    Some(match name {
        "format" => a(1, vec![String], String),
        "translated_format" | "translated_format_in" | "iso_format" | "iso_format_in" => {
            a(1, vec![String, String.optional()], String)
        }
        "calendar" | "calendar_in" | "diff_for_humans" | "diff_for_humans_in" => {
            a(0, vec![Date.optional(), String.optional()], String)
        }
        "locale" => a(0, vec![String], Date),
        "to_iso_string" => a(0, vec![], String.optional()),
        "to_date_string"
        | "to_time_string"
        | "to_date_time_string"
        | "to_datetime_string"
        | "to_iso8601_string"
        | "to_formatted_date_string"
        | "to_day_date_time_string"
        | "to_atom_string"
        | "to_cookie_string"
        | "to_rfc2822_string"
        | "to_rss_string"
        | "to_w3c_string"
        | "tz_abbreviation" => a(0, vec![], String),
        "is_past" | "is_future" | "is_now_or_past" | "is_now_or_future" | "is_today"
        | "is_tomorrow" | "is_yesterday" | "is_weekday" | "is_weekend" | "is_monday"
        | "is_tuesday" | "is_wednesday" | "is_thursday" | "is_friday" | "is_saturday"
        | "is_sunday" | "is_leap_year" | "is_long_year" | "is_long_iso_year"
        | "is_last_of_month" => a(0, vec![], Bool),
        "is_start_of_day"
        | "is_end_of_day"
        | "is_start_of_day_with_precision"
        | "is_end_of_day_with_precision" => a(0, vec![Bool], Bool),
        "is_start_of_day_with_interval" | "is_end_of_day_with_interval" => a(1, vec![String], Bool),
        "is_birthday" => a(0, vec![Date.optional()], Bool),
        "is_same_month_with_year" | "is_same_quarter_with_year" => a(1, vec![Date, Bool], Bool),
        "min" | "max" | "average" => a(0, vec![Date.optional()], Date),
        "closest" | "farthest" => a(2, vec![Date, Date], Date),
        "next" | "previous" => a(1, vec![Int], Date),
        "first_of_month" | "first_of_quarter" | "first_of_year" | "last_of_month"
        | "last_of_quarter" | "last_of_year" | "start_of_week" | "start_of_week_on"
        | "end_of_week" | "end_of_week_on" => a(0, vec![Int.optional()], Date),
        "nth_of_month" | "nth_of_quarter" | "nth_of_year" => {
            a(2, vec![Int, Int], Union(vec![Bool, Date]))
        }
        "set_date" => a(3, vec![Int, Int, Int], Date),
        "set_time" => a(2, vec![Int, Int, Int, Int], Date),
        "set_iso_date" => a(2, vec![Int, Int, Int], Date),
        "copy" => a(0, vec![], Date),
        "add_span" | "sub_span" | "set_timezone" => a(1, vec![String], Date),
        "between" => a(2, vec![Date, Date, Bool], Bool),
        "between_included" | "between_excluded" => a(2, vec![Date, Date], Bool),
        "eq" | "ne" | "gt" | "gte" | "lt" | "lte" => a(1, vec![Date], Bool),
        "timestamp_ms" => a(0, vec![], Int),
        "timestamp_float" => a(0, vec![], Float),
        _ => {
            let (operation, explicit, overflow) = crate::formatting::date_unit_signature(name)?;
            let (required, mut parameters, returns) = match operation {
                "add_" | "sub_" => {
                    let mut parameters = vec![number()];
                    if explicit && overflow {
                        parameters.push(Bool);
                    }
                    (0, parameters, Date)
                }
                "start_of_" | "end_of_" => (0, vec![], Date),
                "diff_in_" => (0, vec![Date.optional(), Bool, Bool], Float),
                "is_same_" => (1, vec![Date], Bool),
                _ => (0, vec![], Bool),
            };
            if explicit {
                parameters.insert(0, String);
            }
            a(required + usize::from(explicit), parameters, returns)
        }
    })
}

pub(super) fn printable(ty: &Ty) -> bool {
    match ty {
        Ty::Option(inner) => printable(inner),
        Ty::Union(types) => types.iter().all(printable),
        Ty::Nominal(TypeDesc::Display { .. }, _)
        | Ty::String
        | Ty::Text
        | Ty::Html
        | Ty::Translation
        | Ty::Date
        | Ty::Slot
        | Ty::Attributes
        | Ty::Int
        | Ty::Float
        | Ty::Bool
        | Ty::Null => true,
        ty => ty.unknown(),
    }
}

struct Collection {
    item: Ty,
    list: bool,
    map_key: Option<Ty>,
    positions: Option<Vec<Ty>>,
}

impl Collection {
    fn key(&self) -> Ty {
        match (&self.map_key, self.list) {
            (Some(key), true) => union(Ty::Int, key.clone()),
            (Some(key), false) => key.clone(),
            (None, _) => Ty::Int,
        }
    }

    fn combined(&self, name: &str, other: Self) -> Ty {
        if let (Some(left), Some(right)) = (&self.positions, &other.positions)
            && left.len().saturating_add(right.len()) <= 128
        {
            // Ordered list operations can prove the types selected by first/last and indexing.
            let items = match name {
                "union" => left
                    .iter()
                    .cloned()
                    .chain(right.iter().skip(left.len()).cloned())
                    .collect(),
                "replace" => {
                    let len = right.len();
                    right.iter().chain(left.iter().skip(len)).cloned().collect()
                }
                _ => left.iter().chain(right).cloned().collect(),
            };
            return Ty::ListLiteral(items);
        }
        let item = union(self.item.clone(), other.item);
        if name == "concat" {
            return self.preserving(item);
        }

        let mut result = Ty::Infer;
        if self.list && other.list {
            result = Ty::list(item.clone());
        }
        if self.map_key.is_some() || other.map_key.is_some() {
            result = union(result, Ty::map(Ty::String, item));
        }
        result
    }

    fn preserving(&self, item: Ty) -> Ty {
        match (&self.map_key, self.list) {
            (Some(key), true) => union(Ty::list(item.clone()), Ty::map(key.clone(), item)),
            (Some(key), false) => Ty::map(key.clone(), item),
            (None, _) => Ty::list(item),
        }
    }
}

impl Run<'_, '_> {
    fn collection_shape(&self, ty: &Ty) -> Option<Collection> {
        self.collection_shape_bounded(ty, &mut 128)
    }

    fn collection_shape_bounded(&self, ty: &Ty, remaining: &mut usize) -> Option<Collection> {
        *remaining = remaining.checked_sub(1)?;
        let collection = match self.resolve(ty) {
            Ty::List(item, _) => Collection {
                list: true,
                item: *item,
                map_key: None,
                positions: None,
            },
            Ty::ListLiteral(items) | Ty::Tuple(items) => Collection {
                list: true,
                item: items.iter().cloned().reduce(union).unwrap_or(Ty::Infer),
                map_key: None,
                positions: Some(items),
            },
            Ty::Map(key, item) => Collection {
                list: false,
                item: *item,
                map_key: Some(*key),
                positions: None,
            },
            Ty::Translation => Collection {
                list: true,
                item: Ty::Translation,
                map_key: Some(Ty::String),
                positions: None,
            },
            Ty::Record(fields) => Collection {
                list: false,
                item: fields.into_values().reduce(union).unwrap_or(Ty::Infer),
                map_key: Some(Ty::String),
                positions: None,
            },
            Ty::Union(types) => {
                let mut types = types.iter();
                let mut combined = self.collection_shape_bounded(types.next()?, remaining)?;
                for ty in types {
                    let branch = self.collection_shape_bounded(ty, remaining)?;
                    combined.positions = None;
                    combined.list |= branch.list;
                    combined.item = union(combined.item, branch.item);
                    if let Some(key) = branch.map_key {
                        combined.map_key = Some(union(combined.map_key.unwrap_or(Ty::Infer), key));
                    }
                }
                combined
            }
            _ => return None,
        };
        Some(collection)
    }

    fn collected(&self, input: &Ty, remaining: &mut usize) -> Ty {
        let Some(next) = remaining.checked_sub(1) else {
            return list_or_map();
        };
        *remaining = next;
        match self.resolve(input) {
            ty @ (Ty::List(..)
            | Ty::ListLiteral(_)
            | Ty::Tuple(_)
            | Ty::Map(..)
            | Ty::Record(_)) => ty,
            Ty::Translation => union(
                Ty::list(Ty::Translation),
                Ty::map(Ty::String, Ty::Translation),
            ),
            Ty::Null => Ty::list(Ty::Infer),
            Ty::Absent(inner) | Ty::Option(inner) => {
                union(self.collected(&inner, remaining), Ty::list(Ty::Infer))
            }
            Ty::Union(types) => {
                let mut result = Ty::Infer;
                for ty in types {
                    if *remaining == 0 {
                        return list_or_map();
                    }
                    result = union(result, self.collected(&ty, remaining));
                }
                result
            }
            ty if ty.unknown() => list_or_map(),
            ty => Ty::list(ty),
        }
    }

    pub(super) fn check_signature(
        &mut self,
        name: &str,
        signature: &Signature,
        args: &[Expr],
        span: Span,
        env: &mut Environment,
    ) -> Ty {
        self.check_signature_with_options(name, signature, args, span, env, false, false)
    }

    fn check_method_signature(
        &mut self,
        name: &str,
        signature: &Signature,
        args: &[Expr],
        span: Span,
        env: &mut Environment,
        exact_arity: bool,
    ) -> Ty {
        self.check_signature_with_options(name, signature, args, span, env, true, exact_arity)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_signature_with_options(
        &mut self,
        name: &str,
        signature: &Signature,
        args: &[Expr],
        span: Span,
        env: &mut Environment,
        deserialize_params: bool,
        exact_arity: bool,
    ) -> Ty {
        let parameters: Vec<_> = if deserialize_params {
            signature
                .parameters
                .iter()
                .map(|param| self.parameter_ty(param))
                .collect()
        } else {
            signature.parameters.iter().cloned().map(Ty::from).collect()
        };
        let required = if exact_arity {
            parameters.len()
        } else {
            parameters
                .iter()
                .rposition(|ty| !matches!(self.resolve(ty), Ty::Option(_)))
                .map_or(0, |i| i + 1)
        };
        let sig = Builtin {
            required,
            parameters,
            variadic: signature.variadic.clone().map(|v| {
                if deserialize_params {
                    self.parameter_ty(&v)
                } else {
                    Ty::from(v)
                }
            }),
            returns: Ty::from(signature.returns.clone()),
        };
        let actual = self.arguments(args, env);
        self.apply(name, sig, args, &actual, span)
    }

    fn parameter_ty(&self, desc: &TypeDesc) -> Ty {
        use crate::shape::Direction;
        fn convert(types: &crate::shape::TypeRegistry, desc: &TypeDesc) -> Ty {
            match desc {
                TypeDesc::Ref(id) => {
                    let direction = if types.get(id, Direction::Deserialize).is_some() {
                        Direction::Deserialize
                    } else {
                        Direction::Serialize
                    };
                    Ty::Nominal(TypeDesc::Ref(id), direction)
                }
                TypeDesc::Option(inner) => Ty::Option(Box::new(convert(types, inner))),
                TypeDesc::List { element, length } => {
                    Ty::List(Box::new(convert(types, element)), *length)
                }
                TypeDesc::Tuple(elements) => Ty::Tuple(
                    elements
                        .iter()
                        .map(|elt| {
                            let ty = convert(types, &elt.ty);
                            if elt.omittable { ty.optional() } else { ty }
                        })
                        .collect(),
                ),
                TypeDesc::Map { key, value } => Ty::Map(
                    Box::new(convert(types, key)),
                    Box::new(convert(types, value)),
                ),
                TypeDesc::Union(items) => {
                    Ty::Union(items.iter().map(|item| convert(types, item)).collect())
                }
                TypeDesc::Display { name, ty } => Ty::Nominal(
                    TypeDesc::Display {
                        name,
                        ty: Box::new((**ty).clone()),
                    },
                    Direction::Deserialize,
                ),
                other => Ty::shape(other.clone(), Direction::Deserialize),
            }
        }
        convert(self.config.types, desc)
    }

    fn check_attribute_bag_method(
        &mut self,
        name: &str,
        signature: &Signature,
        args: &[Expr],
        span: Span,
        env: &mut Environment,
    ) -> Ty {
        for arg in args {
            if matches!(arg.kind, ExprKind::NamedArgument { .. }) {
                self.error(
                    "named-argument",
                    arg.span,
                    format!("`{name}` does not accept named arguments"),
                );
            }
        }
        let parameters: Vec<_> = signature.parameters.iter().cloned().map(Ty::from).collect();
        let required = parameters
            .iter()
            .rposition(|ty| !matches!(self.resolve(ty), Ty::Option(_)))
            .map_or(0, |i| i + 1);
        let sig = Builtin {
            required,
            parameters,
            variadic: signature.variadic.clone().map(Ty::from),
            returns: Ty::from(signature.returns.clone()),
        };
        let mut actual = self.arguments(args, env);
        for (arg, ty) in args.iter().zip(&mut actual) {
            if matches!(operand(arg).kind, ExprKind::Closure { .. })
                || matches!(self.resolve(ty), Ty::Closure(..) | Ty::TemplateClosure(..))
            {
                self.error(
                    "argument-type",
                    arg.span,
                    format!("`{name}` does not accept closure arguments"),
                );
                *ty = Ty::Error;
            }
        }
        self.apply(name, sig, args, &actual, span)
    }

    fn arguments(&mut self, args: &[Expr], env: &mut Environment) -> Vec<Ty> {
        args.iter()
            .map(|arg| self.expr(operand(arg), env))
            .collect()
    }

    fn apply(
        &mut self,
        name: &str,
        signature: Builtin,
        args: &[Expr],
        actual: &[Ty],
        span: Span,
    ) -> Ty {
        let max = signature
            .variadic
            .is_none()
            .then_some(signature.parameters.len());
        self.arity(name, args.len(), signature.required, max, span);
        for (index, (arg, ty)) in args.iter().zip(actual).enumerate() {
            if let Some(expected) = signature
                .parameters
                .get(index)
                .or(signature.variadic.as_ref())
            {
                self.require(ty, expected, arg.span, "argument-type");
            }
        }
        signature.returns
    }

    pub(super) fn arity(
        &mut self,
        name: &str,
        actual: usize,
        min: usize,
        max: Option<usize>,
        span: Span,
    ) {
        if actual < min || max.is_some_and(|max| actual > max) {
            let count = match max {
                Some(max) if min == max => format!("{min}"),
                Some(max) => format!("{min} to {max}"),
                None => format!("at least {min}"),
            };
            self.error(
                "argument-count",
                span,
                format!("`{name}` expects {count} arguments, received {actual}"),
            );
        }
    }

    pub(super) fn call(
        &mut self,
        callee: &Expr,
        args: &CallArgs,
        span: Span,
        env: &mut Environment,
    ) -> Ty {
        let ExprKind::Path(path) = &callee.kind else {
            let bound = self.expr(callee, env);
            return self.call_value(bound, &args.values, span, env);
        };
        let name = env.resolve_path(path);
        if name == "todo" || path.as_slice() == ["todo"] {
            self.arguments(&args.values, env);
            self.error("migration-todo", span, "unresolved migration TODO");
            return Ty::Error;
        }
        if env.bindings.contains_key(&name) {
            let bound = self.expr(callee, env);
            return self.call_value(bound, &args.values, span, env);
        }
        if let Some(signature) = env.helpers.get(&name).cloned() {
            return self.check_signature(&name, &signature, &args.values, span, env);
        }
        if path.len() == 1 && !env.aliases.contains_key(&path[0]) && env.runtime_component_callables
        {
            self.arguments(&args.values, env);
            self.unchecked(
                "runtime-component-call",
                callee.span,
                format!("call to `{name}` depends on runtime component bindings"),
            );
            return Ty::Any;
        }
        if name.starts_with("php::") && !self.report.php_calls.iter().any(|(at, _)| *at == span) {
            self.report.php_calls.push((span, name.clone()));
        }
        let values = &args.values;
        match name.as_str() {
            "isset" | "empty" => {
                self.arity(&name, values.len(), 1, Some(1), span);
                for arg in values {
                    self.guarded(operand(arg), env);
                }
                return Ty::Bool;
            }
            "Some" => {
                self.arity(&name, values.len(), 1, Some(1), span);
                return self
                    .arguments(values, env)
                    .into_iter()
                    .next()
                    .unwrap_or(Ty::Error)
                    .optional();
            }
            "format" => return self.format(values, span, env),
            "php::array_filter" | "php::array_values" => {
                let max = if name == "php::array_filter" { 2 } else { 1 };
                self.arity(&name, values.len(), 1, Some(max), span);
                let Some(arg) = values.first() else {
                    return Ty::Error;
                };
                let input = self.expr(arg, env);
                let (key, item) = self.iterable(&input, arg.span);
                if let Some(callback) = values.get(1) {
                    let result = self.closure(callback, &[item.clone(), key.clone()], env);
                    self.require(&result, &Ty::Bool, callback.span, "closure-result");
                }
                for extra in values.iter().skip(2) {
                    self.expr(extra, env);
                }
                return if max == 1 {
                    Ty::list(item)
                } else {
                    Ty::map(key, item)
                };
            }
            _ => {}
        }
        let builtin = helper(&name).map(|mut signature| {
            if values.len() == 1
                && name
                    .strip_prefix("str::")
                    .is_some_and(string_result_without_arg)
            {
                signature.returns = Ty::String;
            }
            signature
        });
        if builtin.is_none() || registered_precedes_builtin(&name) {
            if let Some(signature) = self.config.helpers.get(&name) {
                let signature = signature.clone();
                return self.check_signature(&name, &signature, values, span, env);
            }
            if self.config.resolver.has_helper(&name) {
                return self.untyped_call("helper", &name, values, span, env);
            }
        }
        let actual = self.arguments(values, env);
        if matches!(name.as_str(), "route" | "action") {
            self.route(&name, values, &actual, span);
        }
        if name == "old"
            && let Some(default) = actual.get(1)
        {
            if let Some(sig) = builtin {
                self.apply(&name, sig, values, &actual, span);
            }
            self.unchecked(
                "old-input",
                span,
                "old input is supplied by the request at runtime",
            );
            return default.clone();
        }
        if name.starts_with("arr::") && builtin.is_some() {
            self.unchecked(
                "array-signature",
                span,
                "static array argument and result types are checked at runtime",
            );
        }
        if let Some(mut sig) = if name == "vite"
            && actual.first().is_some_and(|ty| {
                matches!(
                    self.resolve(ty),
                    Ty::List(..) | Ty::ListLiteral(_) | Ty::Tuple(_)
                )
            }) {
            helper("@vite")
        } else {
            builtin
        } && (!ADAPTER_HELPERS.contains(&name.as_str())
            || self.config.resolver.framework_helper_available(&name))
        {
            match name.as_str() {
                "collect" | "collection::make" | "collection::wrap" => {
                    sig.returns = self.collected(actual.first().unwrap_or(&Ty::Null), &mut 128);
                }
                "str::ucwords" | "str::ucwords_with"
                    if actual.get(1).is_some_and(|ty| self.resolve(ty) == Ty::Null) =>
                {
                    sig.returns = Ty::String;
                }
                "str::substr_replace" | "str::substr_replace_values" => {
                    if let Some(subject) = actual.first() {
                        if !subject.unknown() && self.fits(subject, &Ty::String.optional()) {
                            sig.parameters[2] = Ty::Int.optional();
                            sig.parameters[3] = Ty::Int.optional();
                            sig.returns = Ty::String;
                        } else if let Some(collection) = self.collection_shape(subject) {
                            sig.returns = collection.preserving(Ty::String);
                        }
                    }
                }
                _ => {}
            }
            return self.apply(&name, sig, values, &actual, span);
        }
        self.error(
            "unknown-helper",
            callee.span,
            format!("unknown helper `{name}`"),
        );
        Ty::Error
    }

    pub(super) fn untyped_call(
        &mut self,
        kind: &str,
        name: &str,
        args: &[Expr],
        span: Span,
        env: &mut Environment,
    ) -> Ty {
        self.arguments(args, env);
        self.unchecked(
            "untyped-registration",
            span,
            format!("{kind} `{name}` has no registered signature"),
        );
        Ty::Any
    }

    pub(super) fn directive_helper(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        env: &mut Environment,
    ) {
        if let Some(signature) = self.config.helpers.get(name) {
            self.check_signature(name, signature, args, span, env);
        } else if self.config.resolver.has_helper(name) {
            self.untyped_call("directive helper", name, args, span, env);
        } else if matches!(name, "@vite" | "vite_react_refresh" | "__" | "trans_choice")
            && let Some(signature) = helper(name)
        {
            let actual = self.arguments(args, env);
            self.apply(name, signature, args, &actual, span);
        } else if !self.config.resolver.has_complete_directive_registrations() {
            self.untyped_call("directive", name, args, span, env);
        } else {
            self.arguments(args, env);
            self.error(
                "unknown-directive-helper",
                span,
                format!("directive requires helper `{name}`"),
            );
        }
    }

    fn call_value(&mut self, bound: Ty, args: &[Expr], span: Span, env: &mut Environment) -> Ty {
        let actual = self.arguments(args, env);
        match bound {
            Ty::Attributes => self.apply(
                "attribute bag",
                Builtin::new(0, vec![attribute_data()], Ty::Html),
                args,
                &actual,
                span,
            ),
            Ty::Closure(params, result) => {
                let required = params.len();
                self.apply(
                    "closure",
                    Builtin::new(required, params, *result),
                    args,
                    &actual,
                    span,
                )
            }
            Ty::TemplateClosure(required) => {
                self.arity("closure", args.len(), required, None, span);
                Ty::Html
            }
            other if other.unknown() => other,
            other => {
                self.error(
                    "not-callable",
                    span,
                    format!("{} cannot be called", other.label()),
                );
                Ty::Error
            }
        }
    }

    pub(super) fn method(
        &mut self,
        receiver: &Expr,
        ty: &Ty,
        name: &str,
        args: &CallArgs,
        span: Span,
        env: &mut Environment,
    ) -> Ty {
        let values = &args.values;
        let registered = match ty {
            Ty::Nominal(TypeDesc::Ref(id), _) if *id != crate::check::ATTRIBUTE_BAG_RECEIVER => {
                let key = (id.to_string(), name.to_owned());
                self.config
                    .methods
                    .get(&key)
                    .map(|sig| (sig, self.config.exact_arity_methods.contains(&key)))
            }
            Ty::Service(id) if id != crate::check::ATTRIBUTE_BAG_RECEIVER => {
                let key = (id.clone(), name.to_owned());
                self.config
                    .methods
                    .get(&key)
                    .map(|sig| (sig, self.config.exact_arity_methods.contains(&key)))
            }
            _ => None,
        };
        if let Some((sig, exact_arity)) = registered {
            return self.check_method_signature(name, sig, values, span, env, exact_arity);
        }
        let resolved = self.resolve(ty);
        if resolved == Ty::Any {
            self.arguments(values, env);
            self.unchecked(
                "any-method",
                span,
                format!("method `{name}` is resolved at runtime"),
            );
            return Ty::Any;
        }
        if resolved.unknown() {
            self.arguments(values, env);
            return resolved;
        }
        if resolved == Ty::String && name == "parse" {
            self.arguments(values, env);
            self.arity(name, values.len(), 0, Some(0), span);
            if let [annotation] = args.types.as_slice()
                && matches!(annotation.as_str(), "i64" | "f64")
            {
                return if annotation == "i64" {
                    Ty::Int.optional()
                } else {
                    Ty::Float.optional()
                };
            }
            self.error(
                "parse-type",
                span,
                "`parse` needs one supported type argument",
            );
            return Ty::Error;
        }
        if !args.types.is_empty() {
            self.error(
                "unexpected-type-arguments",
                span,
                format!("`{name}` does not accept type arguments"),
            );
        }
        if resolved == Ty::Slot && name == "has_actual_content" {
            self.arity(name, values.len(), 0, Some(1), span);
            if let Some(callback) = values.first() {
                self.callback(callback, &[Ty::String], env);
            }
            for extra in values.iter().skip(1) {
                self.expr(extra, env);
            }
            return Ty::Bool;
        }
        if resolved == Ty::Attributes && matches!(name, "when" | "unless") {
            self.arity(name, values.len(), 2, Some(3), span);
            if let Some(condition) = values.first() {
                let actual = if matches!(condition.kind, ExprKind::Closure { .. }) {
                    self.callback(condition, &[Ty::Attributes], env)
                } else {
                    match self.expr(condition, env) {
                        Ty::Closure(params, result) => {
                            self.arity(name, params.len(), 0, Some(1), condition.span);
                            if let Some(expected) = params.first() {
                                self.require(
                                    &Ty::Attributes,
                                    expected,
                                    condition.span,
                                    "closure-parameter",
                                );
                            }
                            *result
                        }
                        value => value,
                    }
                };
                self.require(&actual, &Ty::Bool, condition.span, "argument-type");
            }
            let selected = match values.first().map(|test| &test.kind) {
                Some(ExprKind::Literal(Literal::Bool(test))) => {
                    Some(if *test == (name == "when") { 0 } else { 1 })
                }
                _ => None,
            };
            let mut returns = Ty::Infer;
            for index in 0..2 {
                let returned = values.get(index + 1).map_or(Ty::Attributes, |callback| {
                    let result = self.callback(callback, &[Ty::Attributes, Ty::Bool], env);
                    match self.resolve(&result) {
                        Ty::Null => Ty::Attributes,
                        Ty::Option(inner) => union(*inner, Ty::Attributes),
                        _ => result,
                    }
                });
                if selected.is_none_or(|selected| selected == index) {
                    returns = union(returns, returned);
                }
            }
            for extra in values.iter().skip(3) {
                self.expr(extra, env);
            }
            return returns;
        }
        if resolved == Ty::Attributes && matches!(name, "get" | "first") {
            let field = usize::from(name == "get");
            self.arity(name, values.len(), field, Some(field + 1), span);
            if field == 1
                && let Some(key) = values.first()
            {
                let key_type = self.expr(key, env);
                self.require(&key_type, &Ty::String, key.span, "argument-type");
            }
            if let Some(default) = values.get(field) {
                if matches!(default.kind, ExprKind::Closure { .. }) {
                    self.closure(default, &[], env);
                } else {
                    let actual = self.expr(default, env);
                    if let Ty::Closure(params, _) = actual {
                        self.arity(name, params.len(), 0, Some(0), default.span);
                    }
                }
            }
            for extra in values.iter().skip(field + 1) {
                self.expr(extra, env);
            }
            // The attribute can contain any scalar or array, even when a fallback is typed.
            return Ty::Any;
        }
        if resolved == Ty::Attributes && name == "filter" {
            self.arity(name, values.len(), 1, Some(1), span);
            if let Some(callback) = values.first() {
                let result = self.callback(callback, &[Ty::Any, Ty::String], env);
                self.require(&result, &Ty::Bool, callback.span, "closure-result");
            }
            for extra in values.iter().skip(1) {
                self.expr(extra, env);
            }
            return Ty::Attributes;
        }
        if resolved == Ty::Attributes
            && matches!(name, "class" | "style")
            && let [value] = values.as_slice()
            && matches!(value.kind, ExprKind::Map(_) | ExprKind::List(_))
        {
            self.class_or_style(value, name == "class", env);
            return Ty::Attributes;
        }
        if let Some(mut sig) = fixed_method(&resolved, name) {
            let actual = self.arguments(values, env);
            // These one-argument calls on plain strings dispatch to the native methods.
            if resolved == Ty::String
                && values.len() == 1
                && matches!(name, "starts_with" | "ends_with" | "contains")
                && let Some(parameter) = sig.parameters.first_mut()
            {
                *parameter = Ty::String;
            }
            if resolved == Ty::String && name == "replace" && values.len() == 2 {
                sig.parameters[..2].fill(Ty::String);
            }
            if values.is_empty() && string_result_without_arg(name)
                || matches!(name, "ucwords" | "ucwords_with")
                    && actual
                        .first()
                        .is_some_and(|ty| self.resolve(ty) == Ty::Null)
            {
                sig.returns = Ty::String;
            }
            if resolved == Ty::Date && name == "locale" && values.is_empty() {
                sig.returns = Ty::String;
            }
            if resolved == Ty::PageUrls
                && name == "get"
                && let Some(default) = actual.get(1)
            {
                sig.returns = if self.potentially_missing(default) {
                    union(Ty::String, self.present_type(default.clone())).optional()
                } else {
                    union(Ty::String, default.clone())
                };
            }
            if matches!(resolved, Ty::Paginator(_)) && name == "fragment" {
                sig.returns = match actual.first().map(|value| self.resolve(value)) {
                    None | Some(Ty::Null) => sig.returns,
                    Some(Ty::String) => resolved.clone(),
                    _ => union(sig.returns, resolved.clone()),
                };
            }
            if resolved == Ty::Attributes
                && matches!(name, "has" | "has_any" | "missing")
                && values.len() > 1
            {
                sig.parameters[0] = Ty::String;
            }
            if resolved == Ty::Errors && name == "has" && values.len() > 1 {
                sig.parameters[0] = Ty::String.optional();
            }
            if resolved == Ty::Null && name == "unwrap_or" {
                self.apply(name, sig, values, &actual, span);
                return actual.into_iter().next().unwrap_or(Ty::Error);
            }
            return self.apply(name, sig, values, &actual, span);
        }
        if resolved == Ty::Attributes
            && !crate::render::components::is_reserved_attribute_bag_method(name)
            && let Some(sig) = self.config.methods.get(&(
                crate::check::ATTRIBUTE_BAG_RECEIVER.to_owned(),
                name.to_owned(),
            ))
        {
            return self.check_attribute_bag_method(name, sig, values, span, env);
        }
        if let Some(collection) = self.collection_shape(&resolved) {
            if matches!(name, "push" | "prepend" | "insert" | "retain" | "pop") {
                return self.mutation(receiver, &collection, name, args, span, env);
            }
            if let Some(result) = self.collection(&collection, name, values, span, env) {
                return result;
            }
            if let Some((min, max)) = crate::collections::method_arity(name) {
                if crate::eval::is_mutator(name)
                    && let Some(root) = self.mutable_target(receiver, env)
                {
                    env.write(&root, None);
                }
                self.arity(
                    name,
                    values.len(),
                    min,
                    (max < usize::MAX).then_some(max),
                    span,
                );
                self.arguments(values, env);
                self.unchecked(
                    "collection-signature",
                    span,
                    format!(
                        "argument and result types for `{name}` depend on the collection at runtime"
                    ),
                );
                return Ty::Any;
            }
        }
        self.arguments(values, env);
        self.error(
            "unknown-method",
            span,
            format!("no method `{name}` on {}", self.type_name(ty)),
        );
        Ty::Error
    }

    fn callback(&mut self, expr: &Expr, arguments: &[Ty], env: &mut Environment) -> Ty {
        match &expr.kind {
            ExprKind::Closure { params, .. } if params.is_empty() => self.closure(expr, &[], env),
            _ => self.closure(expr, arguments, env),
        }
    }

    fn mutation(
        &mut self,
        receiver: &Expr,
        collection: &Collection,
        name: &str,
        args: &CallArgs,
        span: Span,
        env: &mut Environment,
    ) -> Ty {
        let root = self.mutable_target(receiver, env);
        let values = &args.values;
        let key = collection.key();
        let count = match name {
            "insert" => 2,
            "pop" => 0,
            _ => 1,
        };
        self.arity(name, values.len(), count, Some(count), span);
        let mut inferred = None;
        for (index, arg) in values.iter().enumerate() {
            if name == "retain" && index == 0 {
                let result = self.closure(arg, &[collection.item.clone(), key.clone()], env);
                self.require(&result, &Ty::Bool, arg.span, "closure-result");
            } else {
                let actual = self.expr(arg, env);
                let expected = if name == "insert" && index == 0 {
                    &key
                } else {
                    &collection.item
                };
                self.require(&actual, expected, arg.span, "argument-type");
                if *expected == Ty::Infer && matches!(receiver.kind, ExprKind::Path(_)) {
                    inferred = Some(collection.preserving(actual));
                }
            }
        }
        if let Some(root) = root {
            env.write(&root, inferred);
        }
        if name == "pop" || name == "insert" && collection.map_key.is_some() {
            collection.item.clone().optional()
        } else {
            Ty::Null
        }
    }

    fn collection(
        &mut self,
        collection: &Collection,
        name: &str,
        args: &[Expr],
        span: Span,
        env: &mut Environment,
    ) -> Option<Ty> {
        use Ty::*;
        let item = &collection.item;
        let key = &collection.key();
        let signature = collection_signature(name, args.len(), collection)?;
        let reduce_initial = matches!(name, "reduce" | "reduce_with_keys")
            .then(|| args.get(1).map(|arg| self.expr(arg, env)).unwrap_or(Null));
        self.arity(name, args.len(), signature.min, signature.max, span);
        let mut outputs = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let parameter = signature.parameters.get(index).or(signature.rest.as_ref());
            let parameter = if matches!(parameter, Some(Param::ItemOrPredicate))
                && matches!(&arg.kind, ExprKind::Closure { .. })
            {
                Some(&Param::Predicate)
            } else {
                parameter
            };
            let actual = match parameter {
                Some(Param::Selector) => self.selector(arg, item, key, env),
                Some(Param::PredicateOrSelector) => {
                    let result = self.selector(arg, item, key, env);
                    self.require(&result, &Bool, arg.span, "closure-result");
                    result
                }
                Some(Param::NullablePredicate)
                    if matches!(operand(arg).kind, ExprKind::Literal(Literal::Null)) =>
                {
                    self.expr(arg, env)
                }
                Some(Param::Default) => {
                    if matches!(arg.kind, ExprKind::Closure { .. }) {
                        self.callback(arg, &[], env)
                    } else {
                        let default = self.expr(arg, env);
                        if let Ty::Closure(params, result) = default {
                            self.arity(name, params.len(), 0, Some(0), arg.span);
                            *result
                        } else {
                            default
                        }
                    }
                }
                Some(Param::Predicate | Param::NullablePredicate) => {
                    let result = self.callback(arg, &[item.clone(), key.clone()], env);
                    self.require(&result, &Bool, arg.span, "closure-result");
                    result
                }
                Some(Param::ItemOrPredicate) => self.expr(arg, env),
                Some(Param::Mapper) => self.callback(arg, &[item.clone(), key.clone()], env),
                Some(Param::SpreadMapper) => {
                    let mut parameters = match self.resolve(item) {
                        Ty::Tuple(items) | Ty::ListLiteral(items) => items,
                        Ty::List(element, Some(length)) if length <= 64 => vec![*element; length],
                        Ty::Record(fields) if fields.len() <= 64 => vec![Any; fields.len()],
                        other if other.unknown() || self.collection_shape(&other).is_some() => {
                            self.unchecked(
                                "map-spread-length",
                                arg.span,
                                "the spread argument count and key position are determined at runtime",
                            );
                            if let ExprKind::Closure { params, .. } = &arg.kind {
                                vec![Any; params.len()]
                            } else if let Ty::Closure(params, _) = self.expr(arg, env) {
                                vec![Any; params.len()]
                            } else {
                                Vec::new()
                            }
                        }
                        other => {
                            self.error(
                                "map-spread-item",
                                arg.span,
                                format!("cannot spread {}", other.label()),
                            );
                            Vec::new()
                        }
                    };
                    parameters.push(key.clone());
                    self.callback(arg, &parameters, env)
                }
                Some(Param::Comparator(expected)) => {
                    let result = self.callback(arg, &[expected.clone(), expected.clone()], env);
                    self.require(&result, &Int, arg.span, "closure-result");
                    result
                }
                Some(Param::Reducer) => {
                    let initial = reduce_initial.clone().unwrap_or(Null);
                    let result =
                        self.callback(arg, &[initial.clone(), item.clone(), key.clone()], env);
                    if initial != Null {
                        self.require(&result, &initial, arg.span, "closure-result");
                    }
                    result
                }
                Some(Param::WhereValue) => {
                    let actual = self.expr(arg, env);
                    if index == 1 && args.len() == 3 {
                        self.require(&actual, &String, arg.span, "argument-type");
                    } else if let Some(selected) = outputs.first() {
                        self.require(&actual, selected, arg.span, "argument-type");
                    }
                    actual
                }
                Some(Param::WhereList) => {
                    let actual = self.expr(arg, env);
                    if let Some(selected) = outputs.first() {
                        self.require(
                            &actual,
                            &Union(vec![
                                Ty::list(selected.clone()),
                                Ty::map(Any, selected.clone()),
                            ]),
                            arg.span,
                            "argument-type",
                        );
                    }
                    actual
                }
                Some(Param::Collection) => {
                    let actual = self.expr(arg, env);
                    if self.collection_shape(&actual).is_none() {
                        self.require(
                            &actual,
                            &Union(vec![Ty::list(Any), Ty::map(Any, Any)]),
                            arg.span,
                            "argument-type",
                        );
                    }
                    actual
                }
                Some(Param::Typed(expected)) => {
                    let actual = if index == 1
                        && let Some(initial) = &reduce_initial
                    {
                        initial.clone()
                    } else {
                        self.expr(arg, env)
                    };
                    self.require(&actual, expected, arg.span, "argument-type");
                    actual
                }
                None => self.expr(arg, env),
            };
            outputs.push(actual);
        }
        let selected = outputs.first().unwrap_or(item).clone();
        let preserved = collection.preserving(item.clone());
        let result = match signature.output {
            Output::Fixed(ty) => ty,
            Output::Preserved => preserved,
            Output::Combined => {
                let other = outputs
                    .first()
                    .and_then(|ty| self.collection_shape(ty))
                    .unwrap_or(Collection {
                        item: Any,
                        list: true,
                        map_key: Some(Ty::String),
                        positions: None,
                    });
                collection.combined(name, other)
            }
            Output::CombinedKeys => {
                self.require(item, &Union(vec![String, Int]), span, "collection-key");
                let values = outputs
                    .first()
                    .and_then(|ty| self.collection_shape(ty))
                    .map_or(Any, |other| other.item);
                Ty::map(String, values)
            }
            Output::Map => collection.preserving(selected),
            Output::Values => Ty::list(item.clone()),
            Output::Groups | Output::Keyed => {
                self.require(
                    &selected,
                    &Union(vec![String, Int]),
                    args.first().map_or(span, |a| a.span),
                    "collection-key",
                );
                let value = if matches!(signature.output, Output::Groups) {
                    Ty::list(item.clone())
                } else {
                    item.clone()
                };
                Ty::map(String, value)
            }
            Output::Pluck => outputs.get(1).map_or_else(
                || Ty::list(selected.clone()),
                |key| Ty::map(key.clone(), selected.clone()),
            ),
            Output::Get => outputs.get(1).map_or_else(
                || item.clone().optional(),
                |default| union(item.clone(), default.clone()),
            ),
            Output::First => {
                let edge = matches!(name, "first" | "last");
                if edge
                    && (args.is_empty() || outputs.first() == Some(&Null))
                    && let Some(positions) = &collection.positions
                {
                    return Some(
                        if name == "first" {
                            positions.first()
                        } else {
                            positions.last()
                        }
                        .or_else(|| outputs.get(1))
                        .cloned()
                        .unwrap_or(Null),
                    );
                }
                self.unchecked(
                    "collection-element",
                    span,
                    "collection may have no matching element at runtime",
                );
                if edge {
                    outputs.get(1).map_or_else(
                        || item.clone(),
                        |default| union(item.clone(), default.clone()),
                    )
                } else {
                    item.clone()
                }
            }
            Output::Selected => selected,
            Output::Chunk if name == "chunk" && collection.map_key.is_some() => {
                let part = match args.get(1).map(|arg| &operand(arg).kind) {
                    None | Some(ExprKind::Literal(Literal::Bool(true))) => preserved,
                    Some(ExprKind::Literal(Literal::Bool(false))) => Ty::list(item.clone()),
                    Some(_) => Collection {
                        list: true,
                        map_key: collection.map_key.clone(),
                        item: item.clone(),
                        positions: None,
                    }
                    .preserving(item.clone()),
                };
                Ty::list(part)
            }
            Output::Chunk => Ty::list(preserved),
            Output::Partition => Tuple(vec![preserved.clone(), preserved]),
            Output::Numeric | Output::Average => {
                self.require(
                    &selected,
                    &number(),
                    args.first().map_or(span, |arg| arg.span),
                    "aggregate-type",
                );
                if matches!(signature.output, Output::Average) {
                    Float
                } else {
                    selected
                }
            }
            Output::Pairs | Output::Flat | Output::Buckets => {
                let (mapped_key, mapped_item) =
                    self.iterable(&selected, args.first().map_or(span, |arg| arg.span));
                match signature.output {
                    Output::Flat => collection.preserving(mapped_item),
                    Output::Buckets => Ty::map(mapped_key, Ty::list(mapped_item)),
                    _ => Ty::map(mapped_key, mapped_item),
                }
            }
            Output::Flatten => {
                let mut value = item.clone();
                let mut seen = Vec::new();
                while !seen.contains(&value)
                    && matches!(
                        self.resolve(&value),
                        Ty::List(..) | Ty::ListLiteral(_) | Ty::Map(..) | Ty::Record(_)
                    )
                {
                    seen.push(value.clone());
                    value = self.iterable(&value, span).1;
                }
                Ty::list(value)
            }
            Output::Zip => {
                let mut items = vec![item.clone()];
                for (ty, expr) in outputs.iter().zip(args) {
                    items.push(self.iterable(ty, expr.span).1);
                }
                Ty::list(Tuple(items))
            }
        };
        Some(result)
    }

    fn selector(&mut self, arg: &Expr, item: &Ty, key: &Ty, env: &mut Environment) -> Ty {
        if matches!(arg.kind, ExprKind::Closure { .. }) {
            return self.callback(arg, &[item.clone(), key.clone()], env);
        }
        if let Some(path) = string(arg) {
            return path.split('.').fold(item.clone(), |value, field| {
                self.read_field(&value, field, arg.span, false)
            });
        }
        let actual = self.expr(arg, env);
        if self.resolve(&actual) == Ty::Null {
            return item.clone();
        }
        self.require(
            &actual,
            &Ty::Union(vec![Ty::Int, Ty::String]).optional(),
            arg.span,
            "selector-type",
        );
        self.unchecked(
            "dynamic-selector",
            arg.span,
            "collection field selector is computed at runtime",
        );
        Ty::Any
    }

    fn format(&mut self, args: &[Expr], span: Span, env: &mut Environment) -> Ty {
        let actual = self.arguments(args, env);
        let Some(format) = args.first().and_then(string) else {
            self.error(
                "format-literal",
                span,
                "`format` requires a literal format string",
            );
            return Ty::Error;
        };
        let mut chars = format.chars().peekable();
        let mut positional = 0;
        while let Some(c) = chars.next() {
            if c != '{' && c != '}' {
                continue;
            }
            if chars.next_if_eq(&c).is_some() {
                continue;
            }
            if c == '}' {
                self.error(
                    "format-placeholder",
                    args[0].span,
                    "unmatched closing brace in format string",
                );
                break;
            }
            let mut name = std::string::String::new();
            while chars.peek().is_some_and(|c| *c != '}') {
                name.extend(chars.next());
            }
            if chars.next().is_none() {
                self.error(
                    "format-placeholder",
                    args[0].span,
                    "unclosed placeholder in format string",
                );
                break;
            }
            // The body parser accepts only identifiers and empty positional placeholders.
            if name.is_empty() {
                positional += 1;
            } else if identifier(&name) {
                let ty = self.name(&[name], args[0].span, env, false);
                self.require_printable(&ty, args[0].span);
            } else {
                self.error(
                    "format-placeholder",
                    args[0].span,
                    format!("invalid format placeholder `{name}`"),
                );
            }
        }
        self.arity(
            "format",
            args.len(),
            positional + 1,
            Some(positional + 1),
            span,
        );
        for (arg, ty) in args.iter().zip(actual).skip(1) {
            self.require_printable(&ty, arg.span);
        }
        Ty::String
    }

    pub(super) fn require_printable(&mut self, ty: &Ty, span: Span) {
        if !printable(ty) && !printable(&self.resolve(ty)) {
            self.error(
                "not-printable",
                span,
                format!("{} cannot be printed", self.type_name(ty)),
            );
        }
    }

    fn route(&mut self, helper: &str, args: &[Expr], actual: &[Ty], span: Span) {
        let Some(first) = args.first() else {
            return;
        };
        let Some(name) = string(operand(first)) else {
            self.unchecked(
                "dynamic-route",
                first.span,
                "route name is computed at runtime",
            );
            return;
        };
        let name = if helper == "action" {
            match self.config.resolver.action_alias(name) {
                Some(Ok(alias)) => alias,
                Some(Err(message)) => {
                    self.error("unknown-route-handler", first.span, message);
                    return;
                }
                None => {
                    self.unchecked(
                        "dynamic-route",
                        first.span,
                        "route handlers are resolved at runtime",
                    );
                    return;
                }
            }
        } else {
            name
        };
        let Some(placeholders) = self.config.routes.get(name).or_else(|| {
            let suffix = format!("::{name}");
            let mut matching = self
                .config
                .routes
                .iter()
                .filter(|(route, _)| route.ends_with(&suffix));
            let (_, definition) = matching.next()?;
            matching.next().is_none().then_some(definition)
        }) else {
            self.error(
                "unknown-route",
                first.span,
                format!("unknown route `{name}`"),
            );
            return;
        };
        let expression = args.get(1).map(operand);
        let parameters = actual.get(1).map(|ty| self.resolve(ty));
        let at = expression.map_or(span, |expr| expr.span);
        let mut named = None;
        let items = match parameters {
            Some(Ty::ListLiteral(items) | Ty::Tuple(items)) => items,
            Some(Ty::Record(fields)) => {
                named = Some(fields);
                Vec::new()
            }
            Some(Ty::List(item, Some(length))) => {
                vec![*item; length.min(placeholders.len().saturating_add(1))]
            }
            Some(Ty::List(..) | Ty::Map(..) | Ty::Any) => {
                self.unchecked(
                    "dynamic-route-parameters",
                    at,
                    "route parameter keys or count are only known at runtime",
                );
                return;
            }
            Some(Ty::Null) | None => Vec::new(),
            Some(Ty::Error) => return,
            Some(_) => vec![actual[1].clone()],
        };
        let missing: Vec<_> = placeholders
            .iter()
            .enumerate()
            .filter(|(i, placeholder)| {
                let value = if let Some(fields) = &named {
                    fields.get(&placeholder.name)
                } else {
                    items.get(*i)
                };
                !placeholder.optional && value.is_none_or(|ty| matches!(self.resolve(ty), Ty::Null))
            })
            .map(|(_, p)| p.name.as_str())
            .collect();
        if !missing.is_empty() || items.len() > placeholders.len() {
            let placeholders = placeholders
                .iter()
                .map(|p| format!("{{{}}}", p.name))
                .collect::<Vec<_>>()
                .join(" and ");
            let supplied = named.as_ref().map_or_else(
                || match items.len() {
                    1 => "one positional value".into(),
                    count => format!("{count} positional values"),
                },
                |fields| {
                    format!(
                        "named keys {}",
                        fields.keys().cloned().collect::<Vec<_>>().join(", ")
                    )
                },
            );
            self.error(
                "route-parameters",
                at,
                format!(
                    "route `{name}` has placeholders {placeholders}; this call passes {supplied}"
                ),
            );
        }
        for (index, placeholder) in placeholders.iter().enumerate() {
            let value = if let Some(fields) = &named {
                fields.get(&placeholder.name)
            } else {
                items.get(index)
            };
            if let Some(value) = value
                && !(value == &Ty::Null && missing.contains(&placeholder.name.as_str()))
            {
                self.route_value(value, placeholder, at);
            }
        }
    }

    fn route_value(&mut self, ty: &Ty, param: &Placeholder, span: Span) {
        let expected = Ty::from(param.ty.clone());
        let expected = if param.optional {
            expected.optional()
        } else {
            expected
        };
        if self.members(ty).is_some() || matches!(self.resolve(ty), Ty::Map(..)) {
            if let Some(key) = &param.model_key {
                let value = self.read_field(ty, key, span, false);
                self.require(&value, &expected, span, "route-parameter-type");
            } else {
                self.error(
                    "route-model-key",
                    span,
                    format!("route parameter `{}` has no model key", param.name),
                );
            }
        } else {
            self.require(ty, &expected, span, "route-parameter-type");
        }
    }
}

enum Param {
    Typed(Ty),
    Collection,
    Selector,
    Mapper,
    SpreadMapper,
    Predicate,
    NullablePredicate,
    PredicateOrSelector,
    Default,
    ItemOrPredicate,
    Comparator(Ty),
    Reducer,
    WhereValue,
    WhereList,
}
enum Output {
    Fixed(Ty),
    Preserved,
    Combined,
    CombinedKeys,
    Map,
    Values,
    Groups,
    Keyed,
    Pluck,
    First,
    Get,
    Selected,
    Chunk,
    Partition,
    Numeric,
    Average,
    Pairs,
    Buckets,
    Flat,
    Flatten,
    Zip,
}

struct CollectionSignature {
    min: usize,
    max: Option<usize>,
    parameters: Vec<Param>,
    rest: Option<Param>,
    output: Output,
}

fn collection_signature(
    name: &str,
    arity: usize,
    collection: &Collection,
) -> Option<CollectionSignature> {
    use Output::*;
    use Param::*;
    use Ty::{Any, Bool, Int, String};
    let item = &collection.item;
    let key = &collection.key();
    let access_key = if collection.map_key.is_some() {
        Ty::Union(vec![Int, String])
    } else {
        Int
    };
    let (params, output) = match name {
        "len" => (vec![], Fixed(Int)),
        "is_empty" | "is_not_empty" => (vec![], Fixed(Bool)),
        "contains_one_item" | "contains_many_items" => (vec![NullablePredicate], Fixed(Bool)),
        "to_json" | "to_pretty_json" => (vec![], Fixed(String)),
        "to_css_classes" | "to_css_styles" | "query" => (vec![], Fixed(String)),
        "map" | "transform" => (vec![Mapper], Map),
        "map_spread" => (vec![SpreadMapper], Map),
        "map_with_keys" => (vec![Mapper], Pairs),
        "map_to_dictionary" | "map_to_groups" => (vec![Mapper], Buckets),
        "flat_map" => (vec![Mapper], Flat),
        "reduce" | "reduce_with_keys" => (vec![Reducer, Typed(Any)], Selected),
        "filter" => (vec![NullablePredicate], Preserved),
        "reject" => (vec![ItemOrPredicate], Preserved),
        "every" if arity >= 2 => (vec![Selector, WhereValue, WhereValue], Fixed(Bool)),
        "every" => (vec![PredicateOrSelector], Fixed(Bool)),
        "where_by" => (vec![Predicate], Preserved),
        "where" if arity == 1 => (vec![PredicateOrSelector], Preserved),
        "where" | "where_strict" => (vec![Selector, WhereValue, WhereValue], Preserved),
        "where_in" | "where_not_in" => (vec![Selector, WhereList, Typed(Bool)], Preserved),
        "where_in_strict" | "where_not_in_strict" | "where_between" | "where_not_between" => {
            (vec![Selector, WhereList], Preserved)
        }
        "where_null" | "where_not_null" => (vec![Selector], Preserved),
        "first_where" | "first_or_fail" | "sole" if arity >= 2 => {
            (vec![Selector, WhereValue, WhereValue], First)
        }
        "first_where" | "first_or_fail" | "sole" => (vec![PredicateOrSelector], First),
        "contains" | "contains_strict" | "some" | "doesnt_contain" | "doesnt_contain_strict"
            if arity >= 2 =>
        {
            (vec![Selector, WhereValue, WhereValue], Fixed(Bool))
        }
        "contains" | "contains_strict" | "some" | "doesnt_contain" | "doesnt_contain_strict" => {
            (vec![ItemOrPredicate], Fixed(Bool))
        }
        "first" | "last" => (vec![NullablePredicate, Default], First),
        "pluck" => (vec![Selector, Selector], Pluck),
        "key_by" => (vec![Selector], Keyed),
        "group_by" => (vec![Selector, Typed(Bool)], Groups),
        "keys" => (vec![], Fixed(Ty::list(key.clone()))),
        "values" => (vec![], Values),
        "sum" => (vec![Selector], Numeric),
        "avg" | "average" | "median" => (vec![Selector], Average),
        "min" | "max" => (vec![Selector], Selected),
        "join" => (vec![Typed(String), Typed(String.optional())], Fixed(String)),
        "partition" if arity >= 2 => (vec![Selector, WhereValue, WhereValue], Partition),
        "partition" => (vec![PredicateOrSelector], Partition),
        "chunk" => (vec![Typed(Int), Typed(Bool)], Chunk),
        "sliding" => (vec![Typed(Int), Typed(Int)], Chunk),
        "split_in" | "split" => (vec![Typed(Int)], Chunk),
        "chunk_while" | "chunk_by" => (vec![Predicate], Chunk),
        "flatten" => (vec![Typed(Int)], Flatten),
        "collapse" | "collapse_with_keys" => (vec![], Flatten),
        "take" | "skip" => (vec![Typed(Int)], Preserved),
        "nth" => (vec![Typed(Int), Typed(Int)], Values),
        "slice" => (vec![Typed(Int), Typed(Int)], Preserved),
        "for_page" => (vec![Typed(Int), Typed(Int)], Preserved),
        "take_until" | "take_while" | "skip_until" | "skip_while" => {
            (vec![ItemOrPredicate], Preserved)
        }
        "rev" | "all" | "collect" | "to_array" | "to_base" | "json_serialize" | "sort_desc" => {
            (vec![], Preserved)
        }
        "sort" => (vec![Comparator(item.clone())], Preserved),
        "sort_keys_using" => (vec![Comparator(key.clone())], Preserved),
        "sort_keys" | "sort_recursive" => (vec![Typed(Int), Typed(Bool)], Preserved),
        "sort_keys_desc" | "sort_recursive_desc" => (vec![Typed(Int)], Preserved),
        "sort_by" => (vec![Selector, Typed(Int), Typed(Bool)], Preserved),
        "sort_by_desc" => (vec![Selector, Typed(Int)], Preserved),
        "unique" | "duplicates" => (vec![Selector, Typed(Bool)], Preserved),
        "unique_strict" | "duplicates_strict" => (vec![Selector], Preserved),
        "get" => (
            vec![
                Typed(if arity == 1 {
                    access_key.clone()
                } else {
                    Ty::Union(vec![Int, String])
                }),
                Default,
            ],
            Get,
        ),
        "contains_key" => (vec![Typed(access_key)], Fixed(Bool)),
        "only" | "except" => (
            vec![Typed(
                scalar_or_array(Ty::Union(vec![Int, String])).optional(),
            )],
            Preserved,
        ),
        "merge" | "concat" | "union" | "replace" => (vec![Collection], Combined),
        "combine" => (vec![Collection], CombinedKeys),
        "diff" | "intersect" | "diff_keys" | "intersect_by_keys" => (vec![Collection], Preserved),
        "zip" | "cross_join" => (vec![], Zip),
        _ => return None,
    };
    let (min, max) = crate::collections::method_arity(name)?;
    Some(CollectionSignature {
        min,
        max: (max < usize::MAX).then_some(max),
        parameters: params,
        rest: (max == usize::MAX).then_some(Typed(Any)),
        output,
    })
}

fn identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

pub(super) fn flag_names() -> BTreeSet<&'static str> {
    [
        "pretty_print",
        "hex_tag",
        "hex_amp",
        "hex_apos",
        "hex_quot",
        "unescaped_slashes",
        "unescaped_unicode",
        "preserve_zero_fraction",
        "force_object",
        "throw_on_error",
    ]
    .into_iter()
    .collect()
}

#[cfg(test)]
mod parity;
