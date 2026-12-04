use std::{fmt::Write, sync::LazyLock};

use regex::Regex;

use crate::{LimitExceeded, html::Output};

mod entities;

/// Finish a mail rendered with the text components.
///
/// Laravel collapses runs of two or more CR/LF characters to two LFs,
/// then decodes HTML 4 entities once. The result retains Markdown notation.
pub fn render_text(component_text: &str) -> String {
    render_text_bounded(component_text, usize::MAX).unwrap_or_default()
}

pub(crate) fn render_text_bounded(
    component_text: &str,
    limit: usize,
) -> Result<String, LimitExceeded> {
    static NEWLINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\r\n]{2,}").unwrap());
    static ENTITIES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(#(?:[xX][0-9a-fA-F]+|[0-9]+)|[a-zA-Z][a-zA-Z0-9]*);").unwrap()
    });
    if component_text.len() > limit.saturating_mul(16) {
        return Err(LimitExceeded);
    }
    let text = NEWLINES.replace_all(component_text, "\n\n");
    let mut output = Output::new(limit);
    let mut start = 0;
    for matched in ENTITIES.captures_iter(&text) {
        let Some(entity) = matched.get(0) else {
            continue;
        };
        output
            .write_str(&text[start..entity.start()])
            .map_err(|_| LimitExceeded)?;
        let decoded = decode_entity(&matched[1]);
        output
            .write_str(decoded.as_deref().unwrap_or(entity.as_str()))
            .map_err(|_| LimitExceeded)?;
        start = entity.end();
    }
    output
        .write_str(&text[start..])
        .map_err(|_| LimitExceeded)?;
    Ok(output.text)
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(number) = entity.strip_prefix('#') {
        let number = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse().ok()?
        };
        return match number {
            9 | 10 | 13 | 32..=126 | 160.. => char::from_u32(number).map(String::from),
            _ => None,
        };
    }

    let index = entities::HTML4
        .binary_search_by_key(&entity, |(name, _)| *name)
        .ok()?;
    Some(entities::HTML4[index].1.into())
}

/// Remove HTML tags from a rendered slot for the text layout.
///
/// The mail text layout applies this to each slot before entity decoding.
/// It keeps the tags' inner text and leaves Markdown syntax as written.
pub fn strip_tags(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((text, tag)) = rest.split_once('<') {
        copy_text(&mut output, text);
        rest = tag;
        if tag.as_bytes().first().is_none_or(u8::is_ascii_whitespace) {
            if !tag.is_empty() {
                output.push('<');
            }
        } else if let Some(comment) = tag.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, after)| after);
        } else if let Some(instruction) = tag.strip_prefix('?') {
            rest = instruction_end(instruction);
        } else {
            rest = tag_end(tag);
        }
    }
    copy_text(&mut output, rest);
    output
}

fn copy_text(output: &mut String, text: &str) {
    output.extend(text.chars().filter(|&character| character != '\0'));
}

fn tag_end(tag: &str) -> &str {
    let mut quote = None;
    let mut nested = 0;
    for (index, byte) in tag.bytes().enumerate() {
        match (quote, byte) {
            (Some(current), byte) if current == byte => quote = None,
            (None, b'\'' | b'"') => quote = Some(byte),
            (None, b'<') => nested += 1,
            (None, b'>') if nested == 0 => return &tag[index + 1..],
            (None, b'>') => nested -= 1,
            _ => {}
        }
    }
    ""
}

fn instruction_end(instruction: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, byte) in instruction.bytes().enumerate() {
        match (quote, byte, escaped) {
            (None, b'\'' | b'"', _) => quote = Some(byte),
            (Some(current), byte, false) if current == byte => quote = None,
            (None, b'?', _) if instruction.as_bytes().get(index + 1) == Some(&b'>') => {
                return &instruction[index + 2..];
            }
            _ => {}
        }
        escaped = !escaped && byte == b'\\';
    }
    ""
}
