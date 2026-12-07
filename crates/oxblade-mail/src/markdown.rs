use std::borrow::Cow;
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
    let document = parse_document(&arena, &input, &options);
    let corrected = if input.contains(r"\\|") {
        normalize_table_pipes(&input, document)
    } else {
        None
    };
    let corrected_arena = Arena::new();
    let document = corrected.as_deref().map_or(document, |source| {
        parse_document(&corrected_arena, source, &options)
    });
    let mut html = String::new();
    // Writing to a String is infallible.
    let _ = MailFormatter::format_document(document, &options, &mut html);
    if !html.is_empty() && !html.ends_with('\n') {
        html.push('\n');
    }
    html
}

// League treats a pipe as escaped even after an even run of backslashes.
// In table source, make that run odd so Comrak consumes the escape while
// keeping the same inline text. Only rewrite lines already parsed as rows.
fn normalize_table_pipes(input: &str, document: comrak::nodes::Node<'_>) -> Option<String> {
    let mut rows = document.descendants().filter_map(|node| {
        let data = node.data();
        matches!(data.value, NodeValue::TableRow(_)).then_some(data.sourcepos.start.line)
    });
    let mut next_row = rows.next()?;
    let mut corrected = String::new();
    let mut offset = 0;
    let mut copied = 0;
    for (index, line) in input.split_inclusive('\n').enumerate() {
        let line_number = index + 1;
        if line_number == next_row {
            let mut backslashes = 0usize;
            for (column, byte) in line.bytes().enumerate() {
                if byte == b'\\' {
                    backslashes += 1;
                    continue;
                }
                if byte == b'|' && backslashes != 0 && backslashes.is_multiple_of(2) {
                    let escape = offset + column - 1;
                    corrected.push_str(&input[copied..escape]);
                    copied = escape + 1;
                }
                backslashes = 0;
            }
            let Some(row) = rows.find(|&row| row > line_number) else {
                break;
            };
            next_row = row;
        }
        offset += line.len();
    }
    if copied == 0 {
        return None;
    }
    corrected.push_str(&input[copied..]);
    Some(corrected)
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
