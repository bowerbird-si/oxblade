//! Classify template-local object producers before selecting a translator.

use std::collections::BTreeSet;

use mago_database::file::FileId;
use mago_syntax::{
    cst::{Argument, Call, Expression, Statement},
    lexer::Lexer,
    settings::LexerSettings,
    token::TokenKind,
};
use mago_syntax_core::input::Input;

use crate::{
    migration::attr_end,
    php::{Config, Ty, literal_string, name, parse, ungroup},
    reader::{self, Kind},
    renames::Renames,
};

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct ViewBindings {
    names: BTreeSet<String>,
    dynamic: bool,
    each: bool,
}

impl ViewBindings {
    pub(crate) fn extend(&mut self, source: &str, renames: &Renames) {
        if !source.contains("<x-slot")
            && !source.contains("<x:slot")
            && renames.tag_namespaces.is_empty()
            && !source.as_bytes().windows(5).any(|word| {
                word.eq_ignore_ascii_case(b"@slot") || word.eq_ignore_ascii_case(b"@each")
            })
        {
            return;
        }
        for token in reader::read_with_renames(source, renames) {
            let binding = match token.kind {
                Kind::Slot {
                    binding,
                    closing: false,
                    ..
                } => binding,
                Kind::Directive {
                    name,
                    args: Some(args),
                } if name.eq_ignore_ascii_case("slot") => directive_string(&token.raw[args], 0),
                Kind::Directive { name, args } if name.eq_ignore_ascii_case("each") => {
                    self.each = true;
                    // The item may come from an opaque caller variable, a
                    // collection transform, or another implicit binding.
                    // Without a proof of plain entries, retain main's lowering.
                    args.and_then(|args| directive_string(&token.raw[args], 2))
                }
                _ => continue,
            };
            if let Some(binding) = binding {
                self.names.insert(name(&binding));
            } else {
                self.dynamic = true;
            }
        }
    }

    fn contains(&self, variable: &str) -> bool {
        self.dynamic
            || self.each && oxblade::implicit::directive_bindings("each").contains(&variable)
            || (!self.names.is_empty() && self.names.contains(&name(variable)))
    }
}

fn directive_string(args: &str, position: usize) -> Option<String> {
    let source = format!("<?php probe({args});");
    parse(&source, |statements| {
        let [Statement::OpeningTag(_), Statement::Expression(stmt)] = statements else {
            return Ok(None);
        };
        let Expression::Call(Call::Function(call)) = stmt.expression else {
            return Ok(None);
        };
        let Some(Argument::Positional(arg)) = call.argument_list.arguments.nodes.get(position)
        else {
            return Ok(None);
        };
        Ok(literal_string(ungroup(arg.value))
            .filter(|value| !value.is_empty() && !value.contains('\\'))
            .map(str::to_owned))
    })
    .ok()
    .flatten()
}

pub(crate) fn object_bearing(source: &str, config: &Config) -> bool {
    fragment(source, config, &BTreeSet::new())
}

fn fragment(source: &str, config: &Config, inherited: &BTreeSet<&'static str>) -> bool {
    let tokens = reader::read_with_renames(source, &config.extensions.rename);
    // Bindings can shadow ordinary variables. A read of the reserved name
    // anywhere in the same template is conservatively considered implicit
    // if its provider occurs there, even when control flow would skip it.
    let mut scoped = inherited.clone();
    for token in &tokens {
        if let Kind::Directive { name, .. } = token.kind
            && !name.eq_ignore_ascii_case("each")
        {
            scoped.extend(oxblade::implicit::directive_bindings(
                &name.to_ascii_lowercase(),
            ));
        }
    }
    tokens.into_iter().any(|token| match token.kind {
        Kind::Directive { name, .. } if object_directive(name, config) => true,
        Kind::Php(body) => php(body, config, &scoped),
        Kind::Echo { body, .. }
        | Kind::Directive {
            args: Some(body), ..
        } => php(&token.raw[body], config, &scoped),
        Kind::RawPhp => {
            let body = token.raw.strip_prefix("<?=").or_else(|| token.raw.get(5..));
            body.is_none_or(|body| php(body.trim_end_matches("?>"), config, &scoped))
        }
        Kind::Component { attributes } | Kind::Slot { attributes, .. } => {
            tag(&token.raw[attributes..], config, &scoped)
        }
        Kind::Incomplete => true,
        _ => false,
    })
}

fn tag(mut raw: &str, config: &Config, inherited: &BTreeSet<&'static str>) -> bool {
    let mut scoped = inherited.clone();
    while !raw.is_empty() {
        let start = raw.trim_start();
        if start.starts_with(['@', '{'])
            && let Some((len, kind)) = reader::at(start, None)
        {
            if let Kind::Directive { name, .. } = kind {
                scoped.extend(oxblade::implicit::directive_bindings(
                    &name.to_ascii_lowercase(),
                ));
            }
            match kind {
                Kind::Directive { name, .. } if object_directive(name, config) => return true,
                Kind::Echo { body, .. }
                | Kind::Directive {
                    args: Some(body), ..
                } => {
                    if php(&start[body], config, &scoped) {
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
                && external_object(var, config, &scoped)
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
            php(fragment, config, &scoped)
        } else {
            self::fragment(fragment, config, &scoped)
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

fn external_object(variable: &str, config: &Config, scoped: &BTreeSet<&str>) -> bool {
    let raw = variable.trim_start_matches('$');
    if oxblade::implicit::FIXED.contains(&raw)
        || scoped.contains(raw)
        || config.view_bindings.contains(raw)
    {
        return true;
    }
    config.types.get(&name(variable)).is_some_and(|ty| {
        ty.is_php_collection() || matches!(ty, Ty::Date | Ty::Attributes | Ty::Html | Ty::Callable)
    })
}

fn php(source: &str, config: &Config, scoped: &BTreeSet<&str>) -> bool {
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
            && std::str::from_utf8(next.value).map_or(true, |v| external_object(v, config, scoped))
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
    fn implicit_uses_are_detected_without_a_local_object_producer() {
        let config = Config::default();
        for binding in oxblade::implicit::FIXED {
            for source in [
                format!("{{{{ is_array(${binding}) }}}}"),
                format!("<x-panel :data=\"is_array(${binding})\" />"),
                format!("<x-panel :${binding} />"),
                format!("<?php echo is_array(${binding}); ?>"),
            ] {
                assert!(object_bearing(&source, &config), "{source}");
            }
            assert!(!object_bearing(&format!("{{{{ '${binding}' }}}}"), &config));
        }
        for (directive, end) in [
            ("error('field')", "enderror"),
            ("session('status')", "endsession"),
            ("context('status')", "endcontext"),
            ("auth", "endauth"),
            ("guest", "endguest"),
        ] {
            let name = directive.split('(').next().unwrap();
            for binding in oxblade::implicit::directive_bindings(name) {
                let source = format!("@{directive}{{{{ ${binding} }}}}@{end}");
                assert!(object_bearing(&source, &config), "{source}");
                assert!(!object_bearing(&format!("{{{{ ${binding} }}}}"), &config));
            }
        }
        assert!(!object_bearing(
            "@session('status')none@endsession",
            &config
        ));
    }

    #[test]
    fn implicit_child_bindings_come_from_slot_and_each_callers() {
        let mut config = Config::default();
        for caller in [
            "<x-panel><x-slot:camelHeading>Hi</x-slot:camelHeading></x-panel>",
            "<x-panel><x-slot name='namedFooter'>Hi</x-slot></x-panel>",
            "@component('panel')@slot(('legacyTitle'))Hi@endslot@endcomponent",
            "@each('row', [7], 'row')",
        ] {
            config.view_bindings.extend(caller, &Renames::default());
        }
        for var in ["camelHeading", "namedFooter", "legacyTitle", "key", "row"] {
            assert!(object_bearing(&format!("{{{{ ${var} }}}}"), &config));
        }
        assert!(!object_bearing("{{ $ordinary_input }}", &config));
        assert!(!object_bearing("{{ 'namedFooter' }}", &config));
        config.view_bindings.extend(
            "<x-panel><x-slot :name='$id'>Hi</x-slot></x-panel>",
            &Renames::default(),
        );
        assert!(object_bearing("{{ $arbitrary_slot }}", &config));
    }

    #[test]
    fn each_item_bindings_are_conservative_even_for_dynamic_names() {
        let mut config = Config::default();
        for caller in [
            "@foreach([1] as $entry)@each('item-view', [$loop], ('rowItem'))@endforeach",
            "@each($view, $items, 'otherItem')",
        ] {
            config.view_bindings.extend(caller, &Renames::default());
        }
        assert!(object_bearing("{{ is_array($rowItem) }}", &config));
        assert!(object_bearing("{{ is_array($otherItem) }}", &config));
        assert!(!object_bearing("{{ is_array($ordinaryInput) }}", &config));

        for caller in [
            "@each('item-view', $items, $binding)",
            "@each(view: 'item-view', data: $items, iterator: 'rowItem')",
        ] {
            let mut config = Config::default();
            config.view_bindings.extend(caller, &Renames::default());
            assert!(object_bearing("{{ is_array($anyBinding) }}", &config));
        }
    }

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
