//! Component and slot lowering from Laravel 13.39.0's ComponentTagCompiler (MIT).
//! Resolve classes from Oxblade's registration metadata, never from PHP or by
//! executing a component. The corpus oracle supplies an anonymous fallback.

use std::{
    collections::{BTreeMap, HashSet},
    io::Write as _,
    sync::LazyLock,
};

use indexmap::IndexMap;
use pcre2::bytes::{Captures, Regex};

use super::{GeneratedTag, Projection, Splices};
use crate::{
    lexer::{
        Mode, comment_end, component_name_byte, namespace_name_byte,
        structural::precompiler::{heredoc_end, next_php_open, quoted_end},
        tag_end, tag_shape, take_while,
    },
    loader::{CompileConfig, Loader, MarkerComponent, MarkerComponents},
};

const BAG: &str = r"\{\{\s*\$attributes(?:[^}]+?)?\s*\}\}";
const ATTR: &str = r#"(?<attributes>(?:\s+(?:
    @class(?&paren)|@style(?&paren)|BAG|SHORT|[\w\-:.@PERCENT]+
    (?:=(?:"[^"]*"|'[^']*'|[^'"=<>]+))?
))*\s*)"#;
const PAREN: &str = r"(?(DEFINE)(?<paren>\((?:(?>[^()]+)|(?&paren))*\)))";
const VALUE: &str = r#"(?:"[^"]+"|'[^']+'|[^\s>]+)"#;
const BEGIN: &str = "##BEGIN-COMPONENT-CLASS##";
const END: &str = " @endComponentClass##END-COMPONENT-CLASS##";

fn attributes(slot: bool) -> String {
    ATTR.replace("BAG", BAG)
        .replace("SHORT", if slot { "(?!)" } else { r":\$\w+" })
        .replace("PERCENT", if slot { "" } else { "%" })
}

static SLOT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?x)<\s*x[-:]slot(?:\:(?<inline>\w+(?:-\w+)*))?
        (?:\s+name=(?<name>{VALUE}))?(?:\s+:name=(?<bound>{VALUE}))?
        {}(?<![/=\-])>{PAREN}",
        attributes(true)
    ))
    .ok()
});
static END_SLOT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"</\s*x[-:]slot[^>]*>").ok());
static SELF_CLOSING: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?x)<\s*x[-:]([\w\-:.]*)\s*{}/>{PAREN}",
        attributes(false)
    ))
    .ok()
});
static OPENING: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?x)<\s*x[-:]([\w\-:.]*){}(?<![/=\-])>{PAREN}",
        attributes(false)
    ))
    .ok()
});
static CLOSING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"</\s*x[-:][\w\-:.]*\s*>").ok());

// The anonymous namespace phase of Blade's ComponentTagCompiler. Package
// namespaces keep the delimiter before the directory. Explicit anonymous
// paths are searched only after all of these candidate views.
pub(crate) fn marker_anonymous_view(
    tag: &str,
    namespaces: &BTreeMap<String, String>,
    loader: &impl Loader,
) -> Option<String> {
    fn guess(name: &str, directory: &str) -> String {
        let directory = directory.trim_end_matches('.');
        if let Some((namespace, local)) = name.split_once("::") {
            format!("{namespace}::{directory}.{local}")
        } else {
            format!("{directory}.{name}")
        }
    }

    let default = guess(tag, "components");
    let registered = tag
        .split_once("::")
        .and_then(|(prefix, local)| namespaces.get(prefix).map(|dir| (dir, local)));
    for (stem, local) in std::iter::once((default, tag))
        .chain(registered.map(|(directory, local)| (guess(local, directory), local)))
    {
        let leaf = local.rsplit(['.', ':']).next().unwrap_or(local);
        let index = format!("{stem}.index");
        let repeated = format!("{stem}.{leaf}");
        for view in [stem, index, repeated] {
            if loader.marker_view_exists(&view) {
                return Some(view);
            }
        }
    }
    loader.marker_anonymous_path_view(tag)
}

pub(super) fn lower(
    projection: &mut Projection<'_>,
    targets: Option<&MarkerComponents>,
    compile_config: Option<&CompileConfig>,
    resolve: &mut dyn FnMut(&str) -> Option<String>,
) {
    if !projection
        .text
        .windows(2)
        .any(|s| matches!(s, b"x-" | b"x:"))
    {
        return;
    }
    pass(projection, &SLOT, 1, GeneratedTag::SlotOpen, slot);
    let preserved_slot_ends = compile_config
        .filter(|config| config.has_preserve_slots())
        .map(|config| preserved_slot_end_offsets(&projection.text, config))
        .unwrap_or_default();
    pass(
        projection,
        &END_SLOT,
        1,
        GeneratedTag::SlotEnd,
        |captures, out| {
            let at = captures.get(0).map_or(usize::MAX, |m| m.start());
            if preserved_slot_ends.contains(&at) {
                out.extend_from_slice(b" @endslot ");
            } else {
                out.extend_from_slice(b" @endslot");
            }
        },
    );
    pass(
        projection,
        &SELF_CLOSING,
        BEGIN.len(),
        GeneratedTag::ComponentOpen,
        |tag, out| {
            component(tag, out, targets, resolve);
            out.extend_from_slice(b"\n@endComponentClass##END-COMPONENT-CLASS##");
        },
    );
    pass(
        projection,
        &OPENING,
        BEGIN.len(),
        GeneratedTag::ComponentOpen,
        |tag, out| component(tag, out, targets, resolve),
    );
    pass(
        projection,
        &CLOSING,
        1,
        GeneratedTag::ComponentEnd,
        |_, out| out.extend_from_slice(END.as_bytes()),
    );
}

// Finds `</x-slot...>` offsets whose innermost enclosing component tag resolves
// to a prefix configured with `preserve_slots`. Those closing slot tags emit a
// trailing space after `@endslot` so an immediately following structural
// directive retains its opening marker boundary.
fn preserved_slot_end_offsets(bytes: &[u8], config: &CompileConfig) -> HashSet<usize> {
    let mut preserved = HashSet::new();
    let mut stack: Vec<(String, bool)> = Vec::new();
    let namespaces = config.tag_namespaces();
    let mut at = 0;
    while at < bytes.len() {
        let Some(rel) = bytes[at..].iter().position(|&b| b == b'<') else {
            break;
        };
        at += rel;
        let closing = bytes.get(at + 1) == Some(&b'/');
        let mut prefix_at = at + 1 + usize::from(closing);
        while bytes.get(prefix_at).is_some_and(u8::is_ascii_whitespace) {
            prefix_at += 1;
        }
        let rest = &bytes[prefix_at..];
        let (name_start, namespace) = if rest.starts_with(b"x-") || rest.starts_with(b"x:") {
            (prefix_at + 2, None)
        } else if !namespaces.is_empty() && rest.first().is_some_and(u8::is_ascii_alphabetic) {
            let ns_end = take_while(bytes, prefix_at, namespace_name_byte);
            if bytes.get(ns_end) == Some(&b':')
                && let Ok(ns) = std::str::from_utf8(&bytes[prefix_at..ns_end])
                && let Some(prefix) = namespaces.get(ns)
            {
                (ns_end + 1, Some((ns, prefix.as_str())))
            } else {
                at += 1;
                continue;
            }
        } else {
            at += 1;
            continue;
        };
        let name_end = take_while(bytes, name_start, component_name_byte);
        if name_end == name_start
            || !bytes
                .get(name_end)
                .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'))
        {
            at += 1;
            continue;
        }
        let Ok(local) = std::str::from_utf8(&bytes[name_start..name_end]) else {
            at += 1;
            continue;
        };
        let is_slot = namespace.is_none() && (local == "slot" || local.starts_with("slot:"));
        if is_slot {
            if closing && let Some(end_rel) = bytes[name_end..].iter().position(|&b| b == b'>') {
                if stack.last().is_some_and(|(_, keep)| *keep) {
                    preserved.insert(at);
                }
                at = name_end + end_rel + 1;
                continue;
            }
            at += 1;
            continue;
        }
        let Some(end_at) = tag_end(bytes, name_end, Mode::Template) else {
            at += 1;
            continue;
        };
        let self_closing = !closing && bytes.get(end_at.wrapping_sub(1)) == Some(&b'/');
        let attrs_end = end_at - usize::from(self_closing);
        let attrs = &bytes[name_end..attrs_end];
        let valid_attrs = if closing {
            attrs.iter().all(u8::is_ascii_whitespace)
        } else {
            tag_shape::attributes(attrs, Mode::Template)
        };
        if !valid_attrs {
            at += 1;
            continue;
        }
        let (close_key, canonical_name) = match namespace {
            Some((ns, prefix)) => (format!("{ns}:{local}"), format!("{prefix}-{local}")),
            None => (format!("x:{local}"), local.to_owned()),
        };
        if !closing && !self_closing {
            stack.push((close_key, config.preserves_slots(&canonical_name)));
        } else if closing && let Some(pos) = stack.iter().rposition(|(key, _)| *key == close_key) {
            stack.truncate(pos);
        }
        at = end_at + 1;
    }
    preserved
}

fn pass(
    projection: &mut Projection<'_>,
    pattern: &Option<Regex>,
    head: usize,
    kind: GeneratedTag,
    mut render: impl FnMut(&Captures<'_>, &mut Vec<u8>),
) {
    let Some(pattern) = pattern else { return };
    let mut edits = Splices::default();
    for captures in pattern.captures_iter(&projection.text).flatten() {
        if let Some(full) = captures.get(0) {
            edits.tag(
                &projection.text,
                full.start()..full.end(),
                head,
                kind,
                |out| render(&captures, out),
            );
        }
    }
    projection.apply(edits);
}

fn slot(tag: &Captures<'_>, out: &mut Vec<u8>) {
    let non_empty = |s: &&str| !s.is_empty() && *s != "0";
    let inline = named(tag, "inline").filter(non_empty);
    let name = named(tag, "name").filter(non_empty);
    let bound = named(tag, "bound").filter(non_empty);
    let name_value = inline
        .or(name)
        .or(bound)
        .map(unquote)
        .filter(non_empty)
        .unwrap_or("'slot'");
    let mut bound_keys = HashSet::new();
    let mut attributes = parse_attributes(named(tag, "attributes").unwrap_or(""), &mut bound_keys);
    if inline.is_some() {
        if let Some(value) = name {
            merge_slot_attrs(&mut attributes, &format!("name={value}"), &mut bound_keys);
        } else if let Some(value) = bound {
            merge_slot_attrs(&mut attributes, &format!(":name={value}"), &mut bound_keys);
        }
    }
    let name_value = if inline.is_some() && name_value.contains('-') {
        format!("'{}'", camel(name_value))
    } else if inline.or(name).is_some() {
        format!("'{name_value}'")
    } else {
        name_value.to_owned()
    };
    let _ = write!(out, " @slot({name_value}, null, [");
    write_attrs(
        out,
        attributes
            .iter()
            .map(|(key, attr)| (key.as_str(), attr.as_str())),
        Some(&bound_keys),
    );
    out.extend_from_slice(b"]) ");
}

// The slot callback uses array_merge only when an inline slot name
// also has a name attribute, so only that path renumbers integer keys.
fn merge_slot_attrs(attrs: &mut IndexMap<String, String>, name: &str, bound: &mut HashSet<String>) {
    let extra = parse_attributes(name, bound);
    let mut index = 0;
    *attrs = std::mem::take(attrs)
        .into_iter()
        .chain(extra)
        .map(|(key, value)| {
            let digits = key.strip_prefix('-').unwrap_or(&key);
            if key == "0"
                || (digits.starts_with(|c| matches!(c, '1'..='9')) && key.parse::<i64>().is_ok())
            {
                let key = index.to_string();
                index += 1;
                (key, value)
            } else {
                (key, value)
            }
        })
        .collect();
}

const ANONYMOUS: &str = r"Illuminate\View\AnonymousComponent";
const DYNAMIC: &str = r"Illuminate\View\DynamicComponent";

fn component(
    tag: &Captures<'_>,
    out: &mut Vec<u8>,
    targets: Option<&MarkerComponents>,
    resolve: &mut dyn FnMut(&str) -> Option<String>,
) {
    let name = tag
        .get(1)
        .and_then(|m| std::str::from_utf8(m.as_bytes()).ok())
        .unwrap_or("");
    let mut bound_keys = HashSet::new();
    let attrs = parse_attributes(named(tag, "attributes").unwrap_or(""), &mut bound_keys);
    let target = targets.and_then(|targets| targets.get(name));
    let class = match target {
        Some(MarkerComponent::Class { name, .. }) => name.as_str(),
        None if name == "dynamic-component" => DYNAMIC,
        _ => ANONYMOUS,
    };
    let is_parameter = |key: &str| match target {
        Some(MarkerComponent::Class { parameters, .. }) => parameters.contains(&camel(key)),
        _ => class != DYNAMIC || camel(key) == "component",
    };
    let data: IndexMap<_, _> = attrs
        .iter()
        .filter(|(key, _)| is_parameter(key))
        .map(|(key, attr)| (camel(key), attr))
        .collect();
    let _ = write!(out, "{BEGIN}@component('{class}', '{name}', [");
    if class == ANONYMOUS {
        out.extend_from_slice(b"'view' => ");
        if name.starts_with("mail::") {
            let _ = write!(
                out,
                r"$__env->getContainer()->make(Illuminate\View\Factory::class)->make('{name}')"
            );
        } else if let Some(MarkerComponent::View(view)) = target {
            let _ = write!(out, "'{view}'");
        } else if let Some(view) = resolve(name) {
            let _ = write!(out, "'{view}'");
        } else {
            let _ = write!(out, "'components.{name}'");
        }
        out.extend_from_slice(b",'data' => [");
    }
    write_attrs(
        out,
        data.iter().map(|(key, attr)| (key.as_str(), attr.as_str())),
        None,
    );
    if class == ANONYMOUS {
        out.push(b']');
    }
    let _ = write!(
        out,
        r"])
<?php if (isset($attributes) && $attributes instanceof Illuminate\View\ComponentAttributeBag): ?>
<?php $attributes = $attributes->except(\{class}::ignoredParameterNames()); ?>
<?php endif; ?>
<?php $component->withAttributes(["
    );
    write_attrs(
        out,
        attrs
            .iter()
            .filter(|(key, _)| class == ANONYMOUS || !is_parameter(key))
            .map(|(key, attr)| (key.as_str(), attr.as_str())),
        (class != DYNAMIC).then_some(&bound_keys),
    );
    out.extend_from_slice(b"]); ?>");
}

pub(crate) fn class_identity(tag: &str) -> String {
    let studly = |segment: &str| {
        let camel = camel(segment);
        let mut chars = camel.chars();
        chars
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .chain(chars)
            .collect::<String>()
    };
    format!(
        "App\\View\\Components\\{}",
        tag.split(['.', ':'])
            .filter(|piece| !piece.is_empty())
            .map(studly)
            .collect::<Vec<_>>()
            .join("\\"),
    )
}

pub(crate) fn camel(s: &str) -> String {
    let mut first_word = true;
    let mut out = String::new();
    for word in s.split(['-', '_', ' ']).filter(|word| !word.is_empty()) {
        let mut letters = word.chars();
        if let Some(initial) = letters.next() {
            if first_word {
                out.extend(initial.to_lowercase());
                first_word = false;
            } else {
                out.extend(initial.to_uppercase());
            }
            out.push_str(letters.as_str());
        }
    }
    out
}

fn named<'a>(captures: &Captures<'a>, name: &str) -> Option<&'a str> {
    std::str::from_utf8(captures.name(name)?.as_bytes()).ok()
}

fn unquote(s: &str) -> &str {
    if s.starts_with(['"', '\'']) {
        s.get(1..s.len().saturating_sub(1)).unwrap_or("")
    } else {
        s
    }
}

fn transform(
    input: &str,
    pattern: &Option<Regex>,
    replace: impl Fn(&Captures<'_>) -> String,
) -> String {
    let Some(pattern) = pattern else {
        return input.to_owned();
    };
    let mut out = String::new();
    let mut cursor = 0;
    for captures in pattern.captures_iter(input.as_bytes()).flatten() {
        if let Some(full) = captures.get(0)
            && input.is_char_boundary(full.start())
            && input.is_char_boundary(full.end())
        {
            out.push_str(&input[cursor..full.start()]);
            out.push_str(&replace(&captures));
            cursor = full.end();
        }
    }
    out.push_str(&input[cursor..]);
    out
}

static SHORT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s:\$(?<name>\w+)").ok());
static ATTR_BAG: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s+)\{\{\s*(?<arg>\$attributes(?:[^}]+?(?<!\s))?)\s*\}\}").ok()
});
static CLASS_STYLE: LazyLock<[Option<Regex>; 2]> = LazyLock::new(|| {
    ["class", "style"].map(|kind| Regex::new(&format!(r"@{kind}(?<arg>(?&paren)){PAREN}")).ok())
});
static BIND: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)(?:^|\s+):(?!:)(?<name>[\w\-:.@]+)=").ok());
static ARG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"(?<name>[\w\-:.@%]+)(?:=(?<value>{VALUE}))?")).ok());
static NUMERIC: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?\s*$").ok());

fn parse_attributes(input: &str, bound_keys: &mut HashSet<String>) -> IndexMap<String, String> {
    let input = transform(input, &SHORT, |m| {
        let name = named(m, "name").unwrap_or("");
        format!(r#" :{name}="${name}""#)
    });
    let input = transform(&input, &ATTR_BAG, |m| {
        format!(" :attributes=\"{}\"", named(m, "arg").unwrap_or(""))
    });
    let mut input = input;
    for ((kind, method), pattern) in [("class", "toCssClasses"), ("style", "toCssStyles")]
        .into_iter()
        .zip(CLASS_STYLE.iter())
    {
        input = transform(&input, pattern, |m| {
            let arg = named(m, "arg").unwrap_or("").replace('"', "'");
            format!(r#":{kind}="\Illuminate\Support\Arr::{method}{arg}""#)
        });
    }
    let input = transform(&input, &BIND, |m| {
        format!(" bind:{}=", named(m, "name").unwrap_or(""))
    });
    let Some(pattern) = ARG.as_ref() else {
        return IndexMap::new();
    };
    let mut result = IndexMap::new();
    for m in pattern.captures_iter(input.as_bytes()).flatten() {
        let Some(raw_name) = named(&m, "name") else {
            continue;
        };
        let raw_value = named(&m, "value");
        let bound = raw_name.starts_with("bind:") || raw_value.is_none();
        let name = if raw_value.is_none() {
            raw_name.trim_start_matches("bind:")
        } else {
            raw_name.strip_prefix("bind:").unwrap_or(raw_name)
        };
        if bound {
            bound_keys.insert(name.to_owned());
        }
        let name = if name.starts_with("::") {
            &name[1..]
        } else {
            name
        };
        let raw = unquote(raw_value.unwrap_or("true"));
        let value = if bound {
            raw.to_owned()
        } else {
            format!("'{}'", attribute_echoes(raw))
        };
        result.insert(name.to_owned(), value);
    }
    result
}

fn write_attrs<'a>(
    out: &mut Vec<u8>,
    attrs: impl Iterator<Item = (&'a str, &'a str)>,
    bound_keys: Option<&HashSet<String>>,
) {
    for (i, (name, value)) in attrs.enumerate() {
        if i != 0 {
            out.push(b',');
        }
        if bound_keys.is_some_and(|keys| keys.contains(name))
            && value != "true"
            && !NUMERIC
                .as_ref()
                .is_some_and(|re| re.is_match(value.as_bytes()).unwrap_or(false))
        {
            let _ = write!(
                out,
                r"'{name}' => \Illuminate\View\Compilers\BladeCompiler::sanitizeComponentAttribute({value})"
            );
        } else {
            let _ = write!(out, "'{name}' => {value}");
        }
    }
}

static ECHOES: LazyLock<[Option<Regex>; 3]> = LazyLock::new(|| {
    [
        (r"\{!!", r"!!\}"),
        (r"\{\{\{", r"\}\}\}"),
        (r"\{\{", r"\}\}"),
    ]
    .map(|(open, close)| {
        Regex::new(&format!(
            r"(?s)(?<escape>@)?{open}\s*(?<arg>.+?)\s*{close}(?<line>\r?\n)?"
        ))
        .ok()
    })
});
// Stringable::trim delegates to Str::trim, whose /u whitespace class
// also includes the Laravel invisible-character list and NUL.
fn echo_whitespace(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\0' | '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{2060}'..='\u{2065}' | '\u{206a}'..='\u{206f}' | '\u{2800}'
                | '\u{3164}' | '\u{feff}' | '\u{ffa0}' | '\u{1d159}'
                | '\u{1d173}'..='\u{1d17a}' | '\u{e0020}'
        )
}

fn escape_inline_quotes(input: &str) -> String {
    let mut out = String::new();
    let mut html = 0;
    let bytes = input.as_bytes();
    while let Some(code) = next_php_open(&bytes[html..]) {
        let code = html + code;
        // The recognized open-tag bytes never contain single quotes.
        out.push_str(&input[html..code].replace('\'', "\\'"));
        html = php_end(bytes, code);
        out.push_str(&input[code..html]);
    }
    out.push_str(&input[html..].replace('\'', "\\'"));
    out
}

fn php_end(text: &[u8], mut at: usize) -> usize {
    while let Some(&next) = text.get(at) {
        let tail = &text[at..];
        if tail.starts_with(b"?>") {
            return at + 2;
        }
        if matches!(next, b'\'' | b'"' | b'`') {
            at = quoted_end(text, at).map_or(text.len(), |end| end + 1);
        } else if tail.starts_with(b"<<<")
            && let Some(end) = heredoc_end(tail)
        {
            at += end;
        } else if !tail.starts_with(b"#[")
            && let Some(end) = comment_end(text, at, true)
        {
            if !tail.starts_with(b"/*")
                && let Some(close) = text[at..end].windows(2).position(|pair| pair == b"?>")
            {
                return at + close + 2;
            }
            at = end;
        } else {
            at += 1;
        }
    }
    text.len()
}

fn attribute_echoes(input: &str) -> String {
    let mut result = input.to_owned();
    for (kind, pattern) in ECHOES.iter().enumerate() {
        result = transform(&result, pattern, |m| {
            if named(m, "escape").is_some() {
                let whole = m
                    .get(0)
                    .and_then(|s| std::str::from_utf8(s.as_bytes()).ok())
                    .unwrap_or("");
                return if kind == 1 {
                    whole.to_owned()
                } else {
                    whole[1..].to_owned()
                };
            }
            let captured = named(m, "arg").unwrap_or("");
            let arg = captured.trim_matches(echo_whitespace);
            // The semicolon test is on the capture, not the trimmed value.
            let arg = if captured.ends_with(';') {
                arg.strip_suffix(';').unwrap_or(arg)
            } else {
                arg
            };
            let line = named(m, "line").unwrap_or("");
            if kind == 0 {
                format!("<?php echo {arg}; ?>{line}{line}")
            } else {
                format!("<?php echo e({arg}); ?>{line}{line}")
            }
        });
    }
    escape_inline_quotes(&result)
        .replace("<?php echo ", "'.")
        .replace("; ?>", ".'")
}

#[test]
fn attribute_echoes_keep_php_quotes_and_trim_like_blade() {
    for (input, expected) in [
        ("{{ '?>' }}", "'.e('?>').'"),
        ("{{ \u{a0}1\u{a0} }}", "'.e(1).'"),
        ("{{ \u{200b}1\u{feff} }}", "'.e(1).'"),
        ("{{ 1;\u{a0} }}", "'.e(1;).'"),
        ("<?= '?>' ?>it's HTML", "<?= '?>' ?>it\\'s HTML"),
        (
            "<?php /* ?> */ echo '?>'; ?>it's HTML",
            "<?php /* ?> */ echo '?>'.'it\\'s HTML",
        ),
    ] {
        assert_eq!(attribute_echoes(input), expected, "{input:?}");
    }
}
