use std::{
    cell::Cell,
    collections::HashSet,
    fmt::{self, Write},
};

use dom_query::{Document, NodeData, NodeId, NodeRef};
use html5ever::buffer_queue::BufferQueue;
use html5ever::tokenizer::{EndTag, StartTag, Token, TokenSink, TokenSinkResult, Tokenizer};
use html5ever::tree_builder::TreeBuilder;
use html5ever::{Attribute, LocalName, QualName, ns};

const DEFAULT_DOCTYPE: &str = "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.0 Transitional//EN\" \"http://www.w3.org/TR/REC-html40/loose.dtd\">";

struct MailTree<'a> {
    tree: TreeBuilder<NodeId, Document>,
    explicit: &'a str,
    after_body: Cell<bool>,
}

impl TokenSink for MailTree<'_> {
    type Handle = NodeId;

    fn process_token(&self, mut token: Token, line: u64) -> TokenSinkResult<NodeId> {
        match &mut token {
            Token::TagToken(tag)
                if tag.kind == StartTag && matches!(tag.name.as_ref(), "tbody" | "head") =>
            {
                tag.attrs.push(Attribute {
                    name: QualName::new(None, ns!(), self.explicit.into()),
                    value: "".into(),
                });
            }
            Token::TagToken(tag) if tag.kind == EndTag && &*tag.name == "body" => {
                self.after_body.set(true);
            }
            Token::CharacterTokens(text)
                if self.after_body.get() && text.bytes().all(|byte| byte.is_ascii_whitespace()) =>
            {
                return TokenSinkResult::Continue;
            }
            _ => {}
        }
        self.tree.process_token(token, line)
    }

    fn end(&self) {
        self.tree.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.tree
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

fn marker(html: &str) -> String {
    const PREFIX: &str = "data-oxblade-explicit-";
    let lowercase = html.to_ascii_lowercase();
    let occupied: HashSet<_> = lowercase
        .match_indices(PREFIX)
        .filter_map(|(index, _)| {
            let tail = &lowercase[index + PREFIX.len()..];
            let end = tail
                .find(|ch: char| !ch.is_ascii_digit())
                .unwrap_or(tail.len());
            tail[..end].parse::<usize>().ok()
        })
        .collect();
    let next = (0..=occupied.len())
        .find(|index| !occupied.contains(index))
        .unwrap_or(0);
    format!("{PREFIX}{next}")
}

pub(crate) fn parse(html: &str) -> Document {
    let explicit = marker(html);

    let input = BufferQueue::default();
    input.push_back(html.into());
    let tokenizer = Tokenizer::new(
        MailTree {
            tree: TreeBuilder::new(
                Document::default(),
                html5ever::tree_builder::TreeBuilderOpts {
                    scripting_enabled: false,
                    ..Default::default()
                },
            ),
            explicit: &explicit,
            after_body: Cell::new(false),
        },
        Default::default(),
    );
    while !input.is_empty() {
        let _ = tokenizer.feed(&input);
    }
    tokenizer.end();

    let document = tokenizer.sink.tree.sink;
    // The HTML5 parser adds row groups to presentation tables. DOMDocument
    // leaves direct tr children in place, including for selector matching.
    for node in document.select("tbody, head").nodes() {
        if node.has_attr(&explicit) {
            node.remove_attr(&explicit);
        } else if node.node_name().as_deref() == Some("tbody") {
            for child in node.children() {
                child.remove_from_parent();
                node.insert_before(&child);
            }
            node.remove_from_parent();
        } else if node.children().is_empty() {
            node.remove_from_parent();
        }
    }
    document
}

pub(crate) struct Output {
    pub(crate) text: String,
    limit: usize,
}

impl Output {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
        }
    }
}

impl Write for Output {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > self.limit.saturating_sub(self.text.len()) {
            return Err(fmt::Error);
        }
        self.text.push_str(text);
        Ok(())
    }
}

pub(crate) fn serialize(document: &Document, limit: usize) -> Result<String, fmt::Error> {
    let children = document.root().children();
    let has_doctype = children.iter().any(|node| {
        node.query(|inner| matches!(inner.data, NodeData::Doctype { .. })) == Some(true)
    });
    let mut output = Output::new(limit);
    if !has_doctype {
        writeln!(output, "{DEFAULT_DOCTYPE}")?;
    }
    for node in children {
        if let Some(result) = node.query(|node| match &node.data {
            NodeData::Doctype {
                name,
                public_id,
                system_id,
            } => {
                if public_id.is_empty() && system_id.is_empty() {
                    writeln!(output, "<!doctype {name}>")
                } else if public_id.is_empty() {
                    writeln!(output, "<!DOCTYPE {name} SYSTEM \"{system_id}\">")
                } else if system_id.is_empty() {
                    writeln!(output, "<!DOCTYPE {name} PUBLIC \"{public_id}\">")
                } else {
                    writeln!(
                        output,
                        "<!DOCTYPE {name} PUBLIC \"{public_id}\" \"{system_id}\">"
                    )
                }
            }
            NodeData::Comment { contents } => writeln!(output, "<!--{contents}-->"),
            _ => Ok(()),
        }) {
            result?;
        }
    }
    serialize_tree(document.html_root(), &mut output)?;
    Ok(output.text)
}

enum Part<'a> {
    Node(NodeRef<'a>, bool),
    End(LocalName),
    Newline,
}

fn serialize_tree(root: NodeRef<'_>, output: &mut Output) -> fmt::Result {
    let mut pending = vec![Part::Node(root, false)];
    while let Some(part) = pending.pop() {
        let (node, newline_after) = match part {
            Part::Node(node, newline) => (node, newline),
            Part::End(name) => {
                write!(output, "</{name}>")?;
                continue;
            }
            Part::Newline => {
                output.write_char('\n')?;
                continue;
            }
        };
        let element = node.query(|inner| -> Result<_, fmt::Error> {
            Ok(match &inner.data {
                NodeData::Element(element) => {
                    let name = element.name.local.to_ascii_lowercase();
                    write!(output, "<{name}")?;
                    for attr in &element.attrs {
                        let attr_name: &str = &attr.name.local;
                        let attribute = attr.name.prefix.as_deref();
                        output.write_char(' ')?;
                        if let Some(prefix) = attribute {
                            output.write_str(prefix)?;
                            output.write_char(':')?;
                        }
                        output.write_str(attr_name)?;
                        if !is_boolean(attr_name) {
                            write_attribute(output, &name, attr_name, &attr.value)?;
                        }
                    }
                    output.write_char('>')?;
                    Some(name)
                }
                NodeData::Text { contents } => {
                    let parent = node.parent().and_then(|parent| parent.node_name());
                    if matches!(parent.as_deref(), Some("script" | "style")) {
                        write_numeric_non_ascii(output, contents)?;
                    } else {
                        escape(output, contents, None)?;
                    }
                    None
                }
                NodeData::Comment { contents } => {
                    output.write_str("<!--")?;
                    write_numeric_non_ascii(output, contents)?;
                    output.write_str("-->")?;
                    None
                }
                _ => None,
            })
        });
        let Some(Some(name)) = element.transpose()? else {
            continue;
        };

        if newline_after && is_block(&name) {
            pending.push(Part::Newline);
        }
        if is_void(&name) {
            continue;
        }
        let children = node.children();
        if children.is_empty() {
            if name.as_str() != "li" {
                write!(output, "</{name}>")?;
            }
            continue;
        }
        let format = !name.starts_with('p');
        let around = format && is_block(&name) && children.len() > 1;
        pending.push(Part::End(name));
        if around && children.last().is_some_and(|node| !node.is_text()) {
            pending.push(Part::Newline);
        }
        for (index, &child) in children.iter().enumerate().rev() {
            let separated = format && children.get(index + 1).is_some_and(|next| !next.is_text());
            pending.push(Part::Node(child, separated));
        }
        if around && children.first().is_some_and(|node| !node.is_text()) {
            output.write_char('\n')?;
        }
    }
    Ok(())
}

fn write_attribute(output: &mut Output, tag: &str, name: &str, value: &str) -> fmt::Result {
    let url = matches!(name, "href" | "src" | "action") || (name == "name" && tag == "a");
    let quote = if !url && value.contains('"') && !value.contains('\'') {
        '\''
    } else {
        '"'
    };
    output.write_char('=')?;
    output.write_char(quote)?;
    if url {
        for byte in value.bytes() {
            match byte {
                b'&' => output.write_str("&amp;")?,
                b'<' => output.write_str("&lt;")?,
                b'>' => output.write_str("&gt;")?,
                b if b.is_ascii_alphanumeric() || b"-_.!~*'();@/:=?;#%+,".contains(&b) => {
                    output.write_char(char::from(b))?;
                }
                b => {
                    write!(output, "%{b:02X}")?;
                }
            }
        }
    } else {
        escape(output, value, Some(quote))?;
    }
    output.write_char(quote)?;
    Ok(())
}

fn escape(output: &mut Output, value: &str, quote: Option<char>) -> fmt::Result {
    for ch in value.chars() {
        match ch {
            '&' => output.write_str("&amp;")?,
            '<' => output.write_str("&lt;")?,
            '>' => output.write_str("&gt;")?,
            '"' if quote == Some('"') => output.write_str("&quot;")?,
            _ => output.write_char(ch)?,
        }
    }
    Ok(())
}

fn write_numeric_non_ascii(output: &mut Output, value: &str) -> fmt::Result {
    for ch in value.chars() {
        if ch.is_ascii() {
            output.write_char(ch)?;
        } else {
            write!(output, "&#{};", ch as u32)?;
        }
    }
    Ok(())
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "basefont"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "isindex"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_boolean(name: &str) -> bool {
    matches!(
        name,
        "checked"
            | "compact"
            | "declare"
            | "defer"
            | "disabled"
            | "ismap"
            | "multiple"
            | "nohref"
            | "noresize"
            | "noshade"
            | "nowrap"
            | "readonly"
            | "selected"
    )
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "blockquote"
            | "body"
            | "area"
            | "base"
            | "caption"
            | "center"
            | "col"
            | "colgroup"
            | "dd"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "form"
            | "frame"
            | "frameset"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "hr"
            | "html"
            | "isindex"
            | "legend"
            | "li"
            | "link"
            | "menu"
            | "meta"
            | "noframes"
            | "noscript"
            | "ol"
            | "optgroup"
            | "option"
            | "p"
            | "pre"
            | "style"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "title"
            | "tr"
            | "ul"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_markers_do_not_replace_explicit_attributes() {
        for count in [0, 1, 2, 32, 256] {
            let attributes = (0..count)
                .map(|index| format!(" DATA-OXBLADE-EXPLICIT-{index}=\"keep\""))
                .collect::<String>();
            let html =
                format!("<table><tbody{attributes}><tr><td>Keep rows</td></tr></tbody></table>");
            let document = parse(&html);
            let output = serialize(&document, 20_000).unwrap();
            assert!(output.contains("<tbody"));
            assert_eq!(output.matches("data-oxblade-explicit-").count(), count);
        }
    }

    #[test]
    fn escaping_cannot_expand_past_the_serialization_ceiling() {
        let document = parse("<p>&amp; &lt; &gt;</p>");
        let full = serialize(&document, usize::MAX).unwrap();
        for limit in 0..full.len() {
            assert!(serialize(&document, limit).is_err());
        }
        assert_eq!(serialize(&document, full.len()).unwrap(), full);
    }
}
