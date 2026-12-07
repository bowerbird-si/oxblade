//! Classify template-local object producers before selecting a translator.

use mago_database::file::FileId;
use mago_syntax::{lexer::Lexer, settings::LexerSettings, token::TokenKind};
use mago_syntax_core::input::Input;

use crate::{
    migration::attr_end,
    php::{Config, Ty, name},
    reader::{self, Kind},
};

pub(crate) fn object_bearing(source: &str, config: &Config) -> bool {
    reader::read_with_renames(source, &config.extensions.rename)
        .into_iter()
        .any(|token| match token.kind {
            Kind::Directive { name, .. } if object_directive(name, config) => true,
            Kind::Php(body) => php(body, config),
            Kind::Echo { body, .. }
            | Kind::Directive {
                args: Some(body), ..
            } => php(&token.raw[body], config),
            Kind::RawPhp => {
                let body = token.raw.strip_prefix("<?=").or_else(|| token.raw.get(5..));
                body.is_none_or(|body| php(body.trim_end_matches("?>"), config))
            }
            Kind::Component { attributes } | Kind::Slot { attributes } => {
                tag(&token.raw[attributes..], config)
            }
            Kind::Incomplete => true,
            _ => false,
        })
}

fn tag(mut raw: &str, config: &Config) -> bool {
    while !raw.is_empty() {
        let start = raw.trim_start();
        if start.starts_with(['@', '{'])
            && let Some((len, kind)) = reader::at(start, None)
        {
            match kind {
                Kind::Directive { name, .. } if object_directive(name, config) => return true,
                Kind::Echo { body, .. }
                | Kind::Directive {
                    args: Some(body), ..
                } => {
                    if php(&start[body], config) {
                        return true;
                    }
                }
                Kind::Incomplete => return true,
                _ => {}
            }
            raw = &start[len..];
            continue;
        }
        let end = start
            .find(|c: char| c.is_whitespace() || matches!(c, '=' | '/' | '>'))
            .unwrap_or(start.len());
        let Some(after_key) = start.get(end..) else {
            break;
        };
        let key = &start[..end];
        if end == 0 {
            let Some(ch) = start.chars().next() else {
                break;
            };
            raw = &start[ch.len_utf8()..];
            continue;
        }
        let Some(value) = after_key.trim_start().strip_prefix('=') else {
            if let Some(var) = key.strip_prefix(":$")
                && external_object(var, config)
            {
                return true;
            }
            raw = after_key;
            continue;
        };
        let value = value.trim_start();
        let bound = key.starts_with(':') && !key.starts_with("::");
        let Some(quote) = value.chars().next().filter(|ch| matches!(ch, '\'' | '"')) else {
            if bound {
                return true;
            }
            raw = value;
            continue;
        };
        let close = attr_end(value, 1, quote);
        let fragment = &value[1..close];
        if if bound {
            php(fragment, config)
        } else {
            object_bearing(fragment, config)
        } {
            return true;
        }
        raw = &value[close + usize::from(close < value.len())..];
    }
    false
}

fn object_directive(name: &str, config: &Config) -> bool {
    name.eq_ignore_ascii_case("inject")
        || config
            .extensions
            .directives
            .iter()
            .any(|directive| directive.eq_ignore_ascii_case(name))
}

fn external_object(variable: &str, config: &Config) -> bool {
    config.types.get(&name(variable)).is_some_and(|ty| {
        ty.is_php_collection() || matches!(ty, Ty::Date | Ty::Attributes | Ty::Html | Ty::Callable)
    })
}

fn php(source: &str, config: &Config) -> bool {
    use TokenKind::*;
    let input = Input::new(FileId::new(b"object-source"), source.as_bytes());
    let mut lexer = Lexer::scripting(input, LexerSettings::default());
    let mut previous: Option<(TokenKind, &[u8])> = None;
    while let Some(next) = lexer.advance() {
        let Ok(next) = next else { return true };
        let kind = next.kind;
        if kind.is_trivia() {
            continue;
        }
        if matches!(
            kind,
            New | Clone
                | ObjectCast
                | Eval
                | Include
                | IncludeOnce
                | Require
                | RequireOnce
                | Fn
                | Function
                | Catch
                | Namespace
                | Yield
                | Backtick
                | DollarLeftBrace
                | MinusGreaterThan
                | QuestionMinusGreaterThan
        ) {
            return true;
        }
        if previous.is_some_and(|(kind, _)| kind == ColonColon) && kind != Class {
            return true;
        }
        if kind == Variable
            && std::str::from_utf8(next.value).map_or(true, |v| external_object(v, config))
        {
            return true;
        }
        if kind == LeftParenthesis
            && let Some((before, value)) = previous
        {
            if matches!(
                before,
                Variable | RightParenthesis | RightBracket | RightBrace
            ) {
                return true;
            }
            if matches!(
                before,
                Identifier | FullyQualifiedIdentifier | QualifiedIdentifier
            ) && !plain_function(value)
            {
                return true;
            }
            // Parentheses after control keywords and operators are grouping,
            // not invocations. Dynamic call forms above are conservative.
        }
        previous = Some((kind, next.value));
    }
    false
}

fn plain_function(name: &[u8]) -> bool {
    // These functions return plain scalars/arrays or only select already
    // existing values. A local object producer in an argument is scanned
    // independently. Do not infer this from a helper's lowered Rust type.
    let Ok(name) = std::str::from_utf8(name) else {
        return false;
    };
    let name = name.trim_start_matches('\\').to_ascii_lowercase();
    matches!(
        name.as_str(),
        "abs"
            | "ceil"
            | "floor"
            | "round"
            | "intdiv"
            | "intval"
            | "floatval"
            | "boolval"
            | "strval"
            | "array_keys"
            | "array_values"
            | "array_reverse"
            | "array_slice"
            | "array_merge"
            | "array_key_exists"
            | "array_column"
            | "array_sum"
            | "array_search"
            | "array_fill"
            | "base64_encode"
            | "base64_decode"
            | "count"
            | "sizeof"
            | "data_get"
            | "data_has"
            | "in_array"
            | "is_string"
            | "is_array"
            | "is_int"
            | "is_float"
            | "is_bool"
            | "is_null"
            | "is_numeric"
            | "is_object"
            | "is_scalar"
            | "strlen"
            | "mb_strlen"
            | "substr"
            | "mb_substr"
            | "trim"
            | "ltrim"
            | "rtrim"
            | "strtolower"
            | "strtoupper"
            | "str_contains"
            | "str_starts_with"
            | "str_ends_with"
            | "str_replace"
            | "implode"
            | "join"
            | "explode"
            | "sprintf"
            | "number_format"
            | "max"
            | "min"
            | "range"
            | "json_encode"
            | "htmlspecialchars"
            | "md5"
            | "sha1"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_producers_are_decided_before_any_binding_or_cast() {
        for source in [
            "{{ (string) collect([]) }}",
            "@php $v = (object) []; @endphp",
            "@php($n = make_value())@php($m = 7)",
            "@foreach([3 => collect([])] as $k => $v)@endforeach",
            "<x-button :data=\"($factory)(7)\" />",
            "<x-button :data=\"Str::of('hello')\" />",
            "<x-button title=\"{{ get_value() }}\" />",
            "<?php $x = new stdClass; ?>",
            "@php($value = json_decode('{}'))",
            "@inject('formatter', 'App\\Formatter')",
            "@php namespace App; @endphp{{ count($items) }}",
        ] {
            assert!(object_bearing(source, &Config::default()), "{source}");
        }
        for source in [
            "plain text like collect([]) and $factory()",
            "{{-- {{ collect([]) }} --}}",
            "@verbatim{{ collect([]) }}@endverbatim",
            "{{ 'collect([])' }}",
            "<x-button :data=\"[1, 2]\" ::class=\"new ClientValue()\" />",
            "@php($n = 0)@foreach(array_slice([1], 0) as $v){{ $v }}@endforeach",
            "{{ App\\Model::class }}",
        ] {
            assert!(!object_bearing(source, &Config::default()), "{source}");
        }
    }
}
