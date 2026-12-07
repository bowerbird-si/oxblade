use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write;

use comrak::html::ChildRendering;
use comrak::{
    Arena, Options, create_formatter,
    nodes::{NodeCode, NodeValue},
    parse_document,
};

/// Parse one rendered Markdown slot with Laravel's CommonMark table extension.
///
/// Raw HTML is passed through, as in Laravel's default configuration. Use
/// trusted mail templates and escape untrusted values before parsing.
pub fn parse_markdown(input: &str) -> String {
    let mut options = Options::default();
    options.extension.table = true;
    options.render.r#unsafe = true;

    let arena = Arena::new();
    let input = if input.contains('\r') {
        Cow::Owned(input.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(input)
    };
    let mut document = parse_document(&arena, &input, &options);
    if input.contains(r"\\|")
        && let Some((corrected, marker)) = normalize_table_pipes(&input, document, &options)
    {
        document = parse_document(&arena, &corrected, &options);
        for cell in document
            .descendants()
            .filter(|node| matches!(node.data().value, NodeValue::TableCell))
        {
            for node in cell.descendants() {
                map_inline_fields(&mut node.data_mut().value, |field| {
                    field.contains(&marker).then(|| field.replace(&marker, "|"))
                });
            }
        }
    }
    let mut html = String::new();
    // Writing to a String is infallible.
    let _ = MailFormatter::format_document(document, &options, &mut html);
    if !html.is_empty() && !html.ends_with('\n') {
        html.push('\n');
    }
    html
}

fn map_inline_fields(value: &mut NodeValue, mut map: impl FnMut(&str) -> Option<String>) {
    fn apply<T: AsRef<str> + From<String>>(
        value: &mut T,
        map: &mut impl FnMut(&str) -> Option<String>,
    ) {
        if let Some(replacement) = map(value.as_ref()) {
            *value = replacement.into();
        }
    }

    match value {
        NodeValue::Text(text) => apply(text, &mut map),
        NodeValue::HtmlInline(text) => apply(text, &mut map),
        NodeValue::Code(code) => apply(&mut code.literal, &mut map),
        NodeValue::Link(link) | NodeValue::Image(link) => {
            apply(&mut link.url, &mut map);
            apply(&mut link.title, &mut map);
        }
        _ => {}
    }
}

fn table_pipe_marker(
    input: &str,
    document: comrak::nodes::Node<'_>,
    probe: comrak::nodes::Node<'_>,
) -> String {
    const PREFIX: &str = "+oxbladepipe";
    let mut in_use = HashSet::new();
    let mut reserve = |text: &str| {
        for (start, prefix) in text.match_indices(PREFIX) {
            let suffix = &text[start + prefix.len()..];
            let end = suffix.bytes().take_while(u8::is_ascii_digit).count();
            if suffix.as_bytes().get(end) == Some(&b'+')
                && let Ok(id) = suffix[..end].parse::<usize>()
            {
                in_use.insert(id);
            }
        }
    };
    reserve(input);
    // Character references can spell a marker without its literal source bytes.
    fn reserve_fields(document: comrak::nodes::Node<'_>, reserve: &mut impl FnMut(&str)) {
        for node in document.descendants() {
            map_inline_fields(&mut node.data_mut().value, |field| {
                reserve(field);
                None
            });
        }
    }
    reserve_fields(document, &mut reserve);
    reserve_fields(probe, &mut reserve);
    let mut id = 0;
    while in_use.contains(&id) {
        id += 1;
    }
    format!("{PREFIX}{id}+")
}

// Hide the pipe from the table scanner while removing exactly one backslash,
// as League does. The marker has escapable punctuation at both ends, so the
// inline parser handles the remaining backslashes in their own context. For
// example, plain text consumes an escape; code and raw HTML keep it.
fn normalize_table_pipes(
    input: &str,
    document: comrak::nodes::Node<'_>,
    options: &Options<'_>,
) -> Option<(String, String)> {
    let mut candidates = Vec::new();
    let mut line = 1;
    let mut backslashes = 0usize;
    for (offset, byte) in input.bytes().enumerate() {
        match byte {
            b'\\' => {
                backslashes += 1;
                continue;
            }
            b'|' if backslashes > 0 && backslashes.is_multiple_of(2) => {
                candidates.push((line, offset - 1));
            }
            b'\n' => line += 1,
            _ => {}
        }
        backslashes = 0;
    }
    if candidates.is_empty() {
        return None;
    }

    // Comrak splits both kinds of rows before unescaping their cells. An
    // extra header cell rejects the whole table, but an extra body cell is
    // truncated. Probe with odd runs to find rows the original tree missed,
    // keeping source offsets and letting the parser exclude non-table blocks.
    let mut probe_input = input.as_bytes().to_vec();
    for &(_, escape) in &candidates {
        probe_input[escape - 1] = b'x';
    }
    let probe_input = String::from_utf8(probe_input).ok()?;
    let probe_arena = Arena::new();
    let probe = parse_document(&probe_arena, &probe_input, options);
    let rows: HashSet<_> = probe
        .descendants()
        .filter_map(|node| {
            let data = node.data();
            matches!(data.value, NodeValue::TableRow(_)).then_some(data.sourcepos.start.line)
        })
        .collect();
    let mut edits = candidates
        .into_iter()
        .filter_map(|(line, escape)| rows.contains(&line).then_some(escape))
        .peekable();
    edits.peek()?;

    let marker = table_pipe_marker(input, document, probe);
    let mut corrected = String::with_capacity(input.len());
    let mut copied = 0;
    for escape in edits {
        corrected.push_str(&input[copied..escape]);
        corrected.push_str(&marker);
        copied = escape + 2;
    }
    corrected.push_str(&input[copied..]);
    Some((corrected, marker))
}

create_formatter!(MailFormatter, {
    NodeValue::Link(ref link) => |context, entering| {
        if entering {
            context.write_str("<a")?;
            if !blocked_url(&link.url) {
                context.write_str(" href=\"")?;
                context.escape_href(&link.url)?;
                context.write_char('"')?;
            }
            if !link.title.is_empty() {
                context.write_str(" title=\"")?;
                context.escape(&link.title)?;
                context.write_char('"')?;
            }
            context.write_char('>')?;
        } else {
            context.write_str("</a>")?;
        }
    },
    NodeValue::Image(ref image) => |context, node, entering| {
        if entering {
            context.write_str("<img src=\"")?;
            if !blocked_url(&image.url) {
                context.escape_href(&image.url)?;
            }
            context.write_str("\" alt=\"")?;
            for child in node.descendants().skip(1) {
                match &child.data().value {
                    NodeValue::Text(text) => context.escape(text)?,
                    NodeValue::Code(NodeCode { literal: text, .. })
                    | NodeValue::HtmlInline(text) => context.escape(text)?,
                    NodeValue::LineBreak | NodeValue::SoftBreak => context.write_char('\n')?,
                    _ => {}
                }
            }
            return Ok(ChildRendering::Skip);
        }
        if !image.title.is_empty() {
            context.write_str("\" title=\"")?;
            context.escape(&image.title)?;
        }
        context.write_str("\" />")?;
    },
});

// Comrak's raw HTML switch also enables its unsafe URLs. Apply League's
// scheme filter to Markdown links and images independently of raw HTML.
fn blocked_url(url: &str) -> bool {
    let cleaned = url.replace(['\t', '\n', '\r'], "");
    let url = cleaned.trim_start_matches(|character| character <= ' ');
    let Some((scheme, remainder)) = url.split_once(':') else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("data") {
        let media = remainder.to_ascii_lowercase();
        return !["image/png", "image/gif", "image/jpeg", "image/webp"]
            .iter()
            .any(|prefix| media.starts_with(prefix));
    }
    ["javascript", "vbscript", "file"]
        .iter()
        .any(|blocked| scheme.eq_ignore_ascii_case(blocked))
}
