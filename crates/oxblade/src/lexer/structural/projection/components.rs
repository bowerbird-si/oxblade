//! Anonymous component and slot lowering from Laravel 13.39.0's
//! ComponentTagCompiler (MIT). PHP class resolution is not part of Oxblade's
//! compiler. The corpus oracle uses the same anonymous, non-executing lookup.

use std::{io::Write as _, sync::LazyLock};

use indexmap::IndexMap;
use pcre2::bytes::{Captures, Regex};

use super::{Projection, Splices};

const BAG: &str = r"\{\{\s*\$attributes(?:[^}]+?)?\s*\}\}";
const ATTR: &str = r#"(?<attributes>(?:\s+(?:
    @class(?&paren)|@style(?&paren)|BAG|SHORT|[\w\-:.@PERCENT]+
    (?:=(?:"[^"]*"|'[^']*'|[^'"=<>]+))?
))*\s*)"#;
const PAREN: &str = r"(?(DEFINE)(?<paren>\((?:(?>[^()]+)|(?&paren))*\)))";
const VALUE: &str = r#"(?:"[^"]+"|'[^']+'|[^\s>]+)"#;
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

pub(super) fn lower(projection: &mut Projection<'_>) {
    if !projection
        .text
        .windows(2)
        .any(|s| matches!(s, b"x-" | b"x:"))
    {
        return;
    }
    pass(projection, &SLOT, slot);
    pass(projection, &END_SLOT, |_, out| {
        out.extend_from_slice(b" @endslot")
    });
    pass(projection, &SELF_CLOSING, |tag, out| {
        component(tag, out);
        out.extend_from_slice(b"\n@endComponentClass##END-COMPONENT-CLASS##");
    });
    pass(projection, &OPENING, component);
    pass(projection, &CLOSING, |_, out| {
        out.extend_from_slice(END.as_bytes())
    });
}

fn pass(
    projection: &mut Projection<'_>,
    pattern: &Option<Regex>,
    render: impl Fn(&Captures<'_>, &mut Vec<u8>),
) {
    let Some(pattern) = pattern else { return };
    let mut edits = Splices::default();
    for captures in pattern.captures_iter(&projection.text).flatten() {
        if let Some(full) = captures.get(0) {
            edits.replace(&projection.text, full.start()..full.end(), |out| {
                render(&captures, out)
            });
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
    let mut attributes = parse_attributes(named(tag, "attributes").unwrap_or(""));
    if inline.is_some() {
        if let Some(value) = name {
            attributes.extend(parse_attributes(&format!("name={value}")));
        } else if let Some(value) = bound {
            attributes.extend(parse_attributes(&format!(":name={value}")));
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
        attributes.iter().map(|(key, attr)| (key.as_str(), attr)),
        true,
    );
    out.extend_from_slice(b"]) ");
}

const CLASS: &str = r"Illuminate\View\AnonymousComponent";

fn component(tag: &Captures<'_>, out: &mut Vec<u8>) {
    let name = tag
        .get(1)
        .and_then(|m| std::str::from_utf8(m.as_bytes()).ok())
        .unwrap_or("");
    let attrs = parse_attributes(named(tag, "attributes").unwrap_or(""));
    let data: IndexMap<_, _> = attrs.iter().map(|(key, attr)| (camel(key), attr)).collect();
    let _ = write!(
        out,
        "##BEGIN-COMPONENT-CLASS##@component('{CLASS}', '{name}', ['view' => "
    );
    if name.starts_with("mail::") {
        let _ = write!(
            out,
            r"$__env->getContainer()->make(Illuminate\View\Factory::class)->make('{name}')"
        );
    } else {
        let _ = write!(out, "'components.{name}'");
    }
    out.extend_from_slice(b",'data' => [");
    write_attrs(
        out,
        data.iter().map(|(key, attr)| (key.as_str(), *attr)),
        false,
    );
    let _ = write!(
        out,
        r"]])
<?php if (isset($attributes) && $attributes instanceof Illuminate\View\ComponentAttributeBag): ?>
<?php $attributes = $attributes->except(\{CLASS}::ignoredParameterNames()); ?>
<?php endif; ?>
<?php $component->withAttributes(["
    );
    write_attrs(
        out,
        attrs.iter().map(|(key, attr)| (key.as_str(), attr)),
        true,
    );
    out.extend_from_slice(b"]); ?>");
}

fn camel(s: &str) -> String {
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

struct Attribute {
    bound: bool,
    value: String,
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

fn parse_attributes(input: &str) -> IndexMap<String, Attribute> {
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
    let mut bound_keys = std::collections::HashSet::new();
    let mut result = IndexMap::new();
    for m in pattern.captures_iter(input.as_bytes()).flatten() {
        let Some(raw_name) = named(&m, "name") else {
            continue;
        };
        let raw_value = named(&m, "value");
        let bound = raw_name.starts_with("bind:") || raw_value.is_none();
        let name = raw_name.strip_prefix("bind:").unwrap_or(raw_name);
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
        result.insert(
            name.to_owned(),
            Attribute {
                bound: false,
                value,
            },
        );
    }
    for (name, attr) in &mut result {
        attr.bound = bound_keys.contains(name);
    }
    result
}

fn write_attrs<'a>(
    out: &mut Vec<u8>,
    attrs: impl Iterator<Item = (&'a str, &'a Attribute)>,
    escape: bool,
) {
    for (i, (name, attr)) in attrs.enumerate() {
        if i != 0 {
            out.push(b',');
        }
        let value = &attr.value;
        if escape
            && attr.bound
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
static INLINE_OR_PHP: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?is)<\?(?:=|php(?=\s|$)).*?(?:\?>|$)|(?<quote>')").ok());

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
            let arg = named(m, "arg")
                .unwrap_or("")
                .trim_matches([' ', '\t', '\r', '\n', '\0', '\x0b']);
            let arg = arg.strip_suffix(';').unwrap_or(arg);
            let line = named(m, "line").unwrap_or("");
            if kind == 0 {
                format!("<?php echo {arg}; ?>{line}{line}")
            } else {
                format!("<?php echo e({arg}); ?>{line}{line}")
            }
        });
    }
    result = transform(&result, &INLINE_OR_PHP, |m| {
        if named(m, "quote").is_some() {
            "\\'".to_owned()
        } else {
            m.get(0)
                .and_then(|s| std::str::from_utf8(s.as_bytes()).ok())
                .unwrap_or("")
                .to_owned()
        }
    });
    result.replace("<?php echo ", "'.").replace("; ?>", ".'")
}
