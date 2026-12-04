use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

use oxblade::{engine::Limits, error::Result, value::Value};

use super::integration::fault;

#[derive(Clone, Debug)]
pub(super) struct QueryArgument {
    key: String,
    pairs: Vec<String>,
}

impl QueryArgument {
    pub(super) fn new(key: &str, value: &Value<'_>, limits: &mut Limits) -> Result<Self> {
        let key = encode(key, limits.output)?;
        let mut pairs = Vec::new();
        append(
            &key,
            value,
            &mut pairs,
            &mut limits.expansion,
            &mut limits.output,
            limits.depth.min(64),
        )?;
        Ok(Self { key, pairs })
    }
}

fn append(
    key: &str,
    value: &Value<'_>,
    pairs: &mut Vec<String>,
    remaining: &mut usize,
    bytes: &mut usize,
    depth: usize,
) -> Result<()> {
    *remaining = remaining
        .checked_sub(1)
        .ok_or_else(|| fault("pagination query expansion limit exceeded"))?;
    if key.len() > *bytes {
        return Err(fault("pagination query output limit exceeded"));
    }
    match value.type_name() {
        "list" | "map" => {
            let depth = depth
                .checked_sub(1)
                .ok_or_else(|| fault("pagination query depth limit exceeded"))?;
            for (index, child) in value.entries(*remaining)? {
                let index = encode(
                    &index.display()?,
                    bytes.saturating_sub(key.len()).saturating_sub(6),
                )?;
                append(
                    &format!("{key}%5B{index}%5D"),
                    &child,
                    pairs,
                    remaining,
                    bytes,
                    depth,
                )?;
            }
        }
        _ if value.is_null() => {}
        _ => {
            let available = bytes
                .checked_sub(key.len().saturating_add(2))
                .ok_or_else(|| fault("pagination query output limit exceeded"))?;
            let encoded = if let Some(text) = value.as_str() {
                encode(text, available)?
            } else {
                let text = match value.scalar() {
                    Value::Bool(flag) => if flag { "1" } else { "0" }.to_owned(),
                    _ => value.display()?,
                };
                encode(&text, available)?
            };
            *bytes = available - encoded.len();
            pairs.push(format!("{key}={encoded}"));
        }
    }
    Ok(())
}

fn encode(value: &str, limit: usize) -> Result<String> {
    if value.len() > limit {
        return Err(fault("pagination query output limit exceeded"));
    }
    let mut encoded = String::new();
    for byte in value.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if limit - encoded.len() < if unreserved { 1 } else { 3 } {
            return Err(fault("pagination query output limit exceeded"));
        }
        if unreserved {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    Ok(encoded)
}

pub(super) fn append_query(path: &str, url: &str, args: &[QueryArgument]) -> Option<String> {
    let path = path.split('#').next()?;
    let (base, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
    let separator = if path.contains('?') { '&' } else { '?' };
    let query = base.strip_prefix(path)?.strip_prefix(separator)?;
    let (extra, page) = query.rsplit_once('&').unwrap_or(("", query));
    let (page_key, _) = page.split_once('=')?;
    let replacements: HashMap<_, _> = args
        .iter()
        .enumerate()
        .filter(|(_, argument)| argument.key != page_key)
        .map(|(index, argument)| (argument.key.as_str(), index))
        .collect();
    let mut written = HashSet::new();
    let mut result = Vec::new();
    for pair in extra.split('&').filter(|pair| !pair.is_empty()) {
        let key = pair.split_once('=').map_or(pair, |(key, _)| key);
        let replacement = replacements.get(key).or_else(|| {
            key.split_once("%5B")
                .and_then(|(key, _)| replacements.get(key))
        });
        if let Some(&index) = replacement {
            if written.insert(index) {
                result.extend(args[index].pairs.iter().map(String::as_str));
            }
        } else {
            result.push(pair);
        }
    }
    for (index, argument) in args.iter().enumerate() {
        if argument.key != page_key && written.insert(index) {
            result.extend(argument.pairs.iter().map(String::as_str));
        }
    }
    result.push(page);
    Some(format!("{path}{separator}{}{fragment}", result.join("&")))
}

pub(super) fn replace_fragment(url: &str, fragment: &str) -> String {
    let base = url.split_once('#').map_or(url, |(base, _)| base);
    if fragment.is_empty() || fragment == "0" {
        base.to_owned()
    } else {
        format!("{base}#{fragment}")
    }
}
