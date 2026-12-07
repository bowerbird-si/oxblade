//! Temporary lossless Blade reader. All ranges refer to the unchanged input.

use std::{collections::BTreeMap, ops::Range};

use oxblade::{
    lexer::{Mode, TokenKind, lex},
    span::FileId,
};

use crate::renames::Renames;

pub(crate) struct Token<'a> {
    pub(crate) start: usize,
    pub(crate) raw: &'a str,
    pub(crate) kind: Kind<'a>,
}

pub(crate) enum Kind<'a> {
    Text,
    Comment,
    Verbatim,
    Echo {
        body: Range<usize>,
        raw: bool,
    },
    Directive {
        name: &'a str,
        args: Option<Range<usize>>,
    },
    Component {
        attributes: usize,
    },
    Slot {
        attributes: usize,
        binding: Option<String>,
        closing: bool,
    },
    Php(&'a str),
    RawPhp,
    Incomplete,
}

pub(crate) fn read(source: &str) -> Vec<Token<'_>> {
    read_with_renames(source, &Renames::default())
}

pub(crate) fn read_with_renames<'a>(source: &'a str, renames: &Renames) -> Vec<Token<'a>> {
    let mut tags = component_tags(source, renames);
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut cursor = 0;
    while cursor < source.len() {
        let tail = &source[cursor..];
        let token = tags
            .remove(&cursor)
            .or_else(|| at_with_renames(tail, source[..cursor].chars().next_back(), Some(renames)));
        if let Some((len, kind)) = token {
            if cursor > start {
                tokens.push(Token {
                    start,
                    raw: &source[start..cursor],
                    kind: Kind::Text,
                });
            }
            tokens.push(Token {
                start: cursor,
                raw: &tail[..len],
                kind,
            });
            cursor += len;
            start = cursor;
        } else if let Some(ch) = tail.chars().next() {
            cursor += ch.len_utf8();
        }
    }
    if start < cursor {
        tokens.push(Token {
            start,
            raw: &source[start..cursor],
            kind: Kind::Text,
        });
    }
    tokens
}

pub(crate) fn at(s: &str, previous: Option<char>) -> Option<(usize, Kind<'_>)> {
    at_with_renames(s, previous, None)
}

fn at_with_renames<'a>(
    s: &'a str,
    previous: Option<char>,
    renames: Option<&Renames>,
) -> Option<(usize, Kind<'a>)> {
    if let Some(rest) = s.strip_prefix("{{--") {
        return Some(
            rest.find("--}}")
                .map_or((s.len(), Kind::Incomplete), |end| (end + 8, Kind::Comment)),
        );
    }
    if s.starts_with("@@") {
        return Some((2, Kind::Text));
    }
    let escaped = s.starts_with('@');
    let echo = if escaped { &s[1..] } else { s };
    for (open, close) in [("{{{", "}}}"), ("{{", "}}"), ("{!!", "!!}")] {
        if let Some(rest) = echo.strip_prefix(open) {
            let from = open.len() + usize::from(escaped);
            // Laravel's echo pattern ends at the first literal closer, even inside PHP strings.
            return Some(rest.find(close).map_or((s.len(), Kind::Incomplete), |end| {
                let body = from..from + end;
                let kind = if escaped {
                    Kind::Text
                } else {
                    Kind::Echo {
                        body,
                        raw: open == "{!!",
                    }
                };
                (from + end + close.len(), kind)
            }));
        }
    }
    if s.starts_with("<?=") || fixed_word(s, "<?php") {
        let end = outside_strings(s, 3, "?>").map_or(s.len(), |pos| pos + 2);
        return Some((end, Kind::RawPhp));
    }
    if !s.starts_with('@') || previous.is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let end = 1 + s[1..]
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
        .count();
    let name = &s[1..end];
    if name.is_empty() || !name.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let args_at = end + s[end..].len() - s[end..].trim_start_matches([' ', '\t']).len();
    if s[args_at..].starts_with('(') {
        if let Some(close) = balanced(s, args_at) {
            return Some((
                close + 1,
                Kind::Directive {
                    name,
                    args: Some(args_at + 1..close),
                },
            ));
        }
        if laravel_directive(name)
            || renames.is_some_and(|renames| renames.directives.contains_key(name))
        {
            return Some((s.len(), Kind::Incomplete));
        }
    }
    if name.eq_ignore_ascii_case("verbatim") {
        return Some(
            find_word(s, end, "@endverbatim").map_or((s.len(), Kind::Incomplete), |close| {
                (close + "@endverbatim".len(), Kind::Verbatim)
            }),
        );
    }
    if name.eq_ignore_ascii_case("php") {
        return Some(
            outside_strings(s, end, "@endphp").map_or((s.len(), Kind::Incomplete), |close| {
                (close + "@endphp".len(), Kind::Php(&s[end..close]))
            }),
        );
    }
    Some((end, Kind::Directive { name, args: None }))
}

/// Template directives recognized by the bare Laravel 13 compiler.
pub(crate) fn laravel_directive(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "append"
            | "auth"
            | "aware"
            | "bool"
            | "break"
            | "can"
            | "canany"
            | "cannot"
            | "case"
            | "checked"
            | "choice"
            | "class"
            | "component"
            | "componentfirst"
            | "context"
            | "continue"
            | "csrf"
            | "dd"
            | "default"
            | "disabled"
            | "dump"
            | "each"
            | "else"
            | "elseauth"
            | "elsecan"
            | "elsecanany"
            | "elsecannot"
            | "elseguest"
            | "elseif"
            | "elsepush"
            | "elsepushif"
            | "empty"
            | "endauth"
            | "endcan"
            | "endcanany"
            | "endcannot"
            | "endcomponent"
            | "endcomponentclass"
            | "endcomponentfirst"
            | "endcontext"
            | "endempty"
            | "endenv"
            | "enderror"
            | "endfor"
            | "endforeach"
            | "endforelse"
            | "endfragment"
            | "endguest"
            | "endif"
            | "endisset"
            | "endlang"
            | "endonce"
            | "endphp"
            | "endprepend"
            | "endprependonce"
            | "endproduction"
            | "endpush"
            | "endpushif"
            | "endpushonce"
            | "endsection"
            | "endsession"
            | "endslot"
            | "endswitch"
            | "endunless"
            | "endverbatim"
            | "endwhile"
            | "env"
            | "error"
            | "extends"
            | "extendsfirst"
            | "fonts"
            | "for"
            | "foreach"
            | "forelse"
            | "fragment"
            | "guest"
            | "hassection"
            | "hasstack"
            | "if"
            | "include"
            | "includefirst"
            | "includeif"
            | "includeisolated"
            | "includeunless"
            | "includewhen"
            | "inject"
            | "isset"
            | "js"
            | "json"
            | "lang"
            | "method"
            | "once"
            | "overwrite"
            | "parent"
            | "php"
            | "prepend"
            | "prependonce"
            | "production"
            | "props"
            | "push"
            | "pushif"
            | "pushonce"
            | "readonly"
            | "required"
            | "section"
            | "sectionmissing"
            | "selected"
            | "session"
            | "show"
            | "slot"
            | "stack"
            | "stop"
            | "style"
            | "switch"
            | "unless"
            | "unset"
            | "use"
            | "verbatim"
            | "vite"
            | "vitereactrefresh"
            | "while"
            | "yield"
    )
}

fn fixed_word(s: &str, word: &str) -> bool {
    s.get(..word.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(word))
        && !s
            .as_bytes()
            .get(word.len())
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn find_word(s: &str, start: usize, word: &str) -> Option<usize> {
    (start..s.len()).find(|&index| s.get(index..).is_some_and(|tail| fixed_word(tail, word)))
}

fn component_tags<'a>(source: &'a str, renames: &Renames) -> BTreeMap<usize, (usize, Kind<'a>)> {
    if renames.tag_namespaces.is_empty() && !source.contains("<x-") && !source.contains("<x:") {
        return BTreeMap::new();
    }
    lex(FileId(0), source, &renames.tag_table(), Mode::Lossless)
        .tokens
        .into_iter()
        .filter_map(|token| {
            let TokenKind::Tag(tag) = token.kind else {
                return None;
            };
            let start = token.span.start as usize;
            let attributes = tag.attributes.start as usize - start;
            let kind = if tag.is_slot() {
                Kind::Slot {
                    attributes,
                    binding: (!tag.closing)
                        .then(|| oxblade::parser::static_slot_name(source, &tag))
                        .flatten(),
                    closing: tag.closing,
                }
            } else {
                Kind::Component { attributes }
            };
            Some((start, (token.span.end as usize - start, kind)))
        })
        .collect()
}

pub(crate) fn balanced(s: &str, open: usize) -> Option<usize> {
    let opener = *s.as_bytes().get(open)?;
    let closer = match opener {
        b'(' => b')',
        b'[' => b']',
        _ => return None,
    };
    let mut depth = 1;
    let mut pos = open + 1;
    while pos < s.len() {
        if let Some(end) = skip_php(s, pos, false) {
            pos = end;
            continue;
        }
        match s.as_bytes()[pos] {
            byte if byte == opener => depth += 1,
            byte if byte == closer => {
                depth -= 1;
                if depth == 0 {
                    return Some(pos);
                }
            }
            _ => {}
        }
        pos += 1;
    }
    None
}

fn outside_strings(s: &str, mut pos: usize, closer: &str) -> Option<usize> {
    while pos < s.len() {
        if s.get(pos..).is_some_and(|tail| {
            fixed_word(tail, closer) || (closer == "?>" && tail.starts_with(closer))
        }) {
            return Some(pos);
        }
        pos = skip_php(s, pos, closer == "?>").unwrap_or(pos + 1);
    }
    None
}

fn skip_php(s: &str, pos: usize, raw: bool) -> Option<usize> {
    let tail = s.get(pos..)?;
    let first = *tail.as_bytes().first()?;
    if matches!(first, b'\'' | b'"' | b'`') {
        let mut escape = false;
        for (index, byte) in tail.bytes().enumerate().skip(1) {
            if byte == first && !escape {
                return Some(pos + index + 1);
            }
            escape = byte == b'\\' && !escape;
        }
        return Some(s.len());
    }
    if let Some(comment) = tail.strip_prefix("/*") {
        return Some(comment.find("*/").map_or(s.len(), |end| pos + end + 4));
    }
    if tail.starts_with("//") || (first == b'#' && !tail.starts_with("#[")) {
        let newline = tail.find('\n').unwrap_or(tail.len());
        let end = if raw {
            tail[..newline].find("?>").unwrap_or(newline)
        } else {
            newline
        };
        return Some(pos + end);
    }
    if let Some(header) = tail.strip_prefix("<<<") {
        let (label, _) = header.split_once('\n')?;
        let label = label.trim().trim_matches(['\'', '"']);
        if !label.is_empty()
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            let mut cursor = pos + tail.find('\n')? + 1;
            for line in s[cursor..].split_inclusive('\n') {
                let trimmed = line.trim_start_matches([' ', '\t']);
                if fixed_word(trimmed, label) {
                    return Some(cursor + line.len() - trimmed.len() + label.len());
                }
                cursor += line.len();
            }
            return Some(s.len());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_round_trip_and_skip_blade_escapes() {
        let input = "🌍 @{{ client }} @@if {{ 'a' }}\n{{-- @if($a) --}}\n@verbatim {{ $x }} @endverbatim\n<x-slot:name :title=\"$a > 1\">a</x-slot:name>\n@php $a = '@endphp'; @endphp";
        let tokens = read(input);
        assert_eq!(
            tokens.iter().map(|token| token.raw).collect::<String>(),
            input
        );
        assert_eq!(
            tokens
                .iter()
                .filter(|token| matches!(token.kind, Kind::Echo { .. }))
                .count(),
            1
        );
        assert_eq!(
            tokens
                .iter()
                .filter(|token| matches!(token.kind, Kind::Slot { .. }))
                .count(),
            2
        );
        assert_eq!(
            tokens
                .iter()
                .filter(|token| matches!(token.kind, Kind::Php(_)))
                .count(),
            1
        );
    }
}
