use std::{cell::Cell, fmt::Write};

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

pub(crate) fn parse(html: &str) -> Document {
    let lowercase = html.to_ascii_lowercase();
    let mut explicit = String::from("data-oxblade-explicit");
    while lowercase.contains(&explicit) {
        explicit.push('_');
    }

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

pub(crate) fn serialize(document: &Document) -> String {
    let root = document.html_root();
    let mut prefix = String::new();
    let mut found_doctype = false;
    for node in document.root().children() {
        node.query(|node| match &node.data {
            NodeData::Doctype {
                name,
                public_id,
                system_id,
            } => {
                if public_id.is_empty() && system_id.is_empty() {
                    let _ = writeln!(prefix, "<!doctype {name}>");
                } else if public_id.is_empty() {
                    let _ = writeln!(prefix, "<!DOCTYPE {name} SYSTEM \"{system_id}\">");
                } else if system_id.is_empty() {
                    let _ = writeln!(prefix, "<!DOCTYPE {name} PUBLIC \"{public_id}\">");
                } else {
                    let _ = writeln!(
                        prefix,
                        "<!DOCTYPE {name} PUBLIC \"{public_id}\" \"{system_id}\">"
                    );
                }
                found_doctype = true;
            }
            NodeData::Comment { contents } => {
                let _ = writeln!(prefix, "<!--{contents}-->");
            }
            _ => {}
        });
    }
    if !found_doctype {
        prefix.insert(0, '\n');
        prefix.insert_str(0, DEFAULT_DOCTYPE);
    }
    serialize_tree(root, &mut prefix);
    prefix
}

enum Part<'a> {
    Node(NodeRef<'a>, bool),
    End(LocalName),
    Newline,
}

fn serialize_tree(root: NodeRef<'_>, output: &mut String) {
    let mut pending = vec![Part::Node(root, false)];
    while let Some(part) = pending.pop() {
        let (node, newline_after) = match part {
            Part::Node(node, newline) => (node, newline),
            Part::End(name) => {
                let _ = write!(output, "</{name}>");
                continue;
            }
            Part::Newline => {
                output.push('\n');
                continue;
            }
        };
        let element = node.query(|inner| match &inner.data {
            NodeData::Element(element) => {
                let name = element.name.local.to_ascii_lowercase();
                let _ = write!(output, "<{name}");
                for attr in &element.attrs {
                    let attr_name: &str = &attr.name.local;
                    let attribute = attr.name.prefix.as_deref();
                    output.push(' ');
                    if let Some(prefix) = attribute {
                        output.push_str(prefix);
                        output.push(':');
                    }
                    output.push_str(attr_name);
                    if !is_boolean(attr_name) {
                        write_attribute(output, &name, attr_name, &attr.value);
                    }
                }
                output.push('>');
                Some(name)
            }
            NodeData::Text { contents } => {
                let parent = node.parent().and_then(|parent| parent.node_name());
                if matches!(parent.as_deref(), Some("script" | "style")) {
                    write_numeric_non_ascii(output, contents);
                } else {
                    escape(output, contents, None);
                }
                None
            }
            NodeData::Comment { contents } => {
                output.push_str("<!--");
                write_numeric_non_ascii(output, contents);
                output.push_str("-->");
                None
            }
            _ => None,
        });
        let Some(Some(name)) = element else {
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
                let _ = write!(output, "</{name}>");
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
            output.push('\n');
        }
    }
}

fn write_attribute(output: &mut String, tag: &str, name: &str, value: &str) {
    let url = matches!(name, "href" | "src" | "action") || (name == "name" && tag == "a");
    let quote = if !url && value.contains('"') && !value.contains('\'') {
        '\''
    } else {
        '"'
    };
    output.push('=');
    output.push(quote);
    if url {
        for byte in value.bytes() {
            match byte {
                b'&' => output.push_str("&amp;"),
                b'<' => output.push_str("&lt;"),
                b'>' => output.push_str("&gt;"),
                b if b.is_ascii_alphanumeric() || b"-_.!~*'();@/:=?;#%+,".contains(&b) => {
                    output.push(char::from(b));
                }
                b => {
                    let _ = write!(output, "%{b:02X}");
                }
            }
        }
    } else {
        escape(output, value, Some(quote));
    }
    output.push(quote);
}

fn escape(output: &mut String, value: &str, quote: Option<char>) {
    for ch in value.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' if quote == Some('"') => output.push_str("&quot;"),
            _ => output.push(ch),
        }
    }
}

fn write_numeric_non_ascii(output: &mut String, value: &str) {
    for ch in value.chars() {
        if ch.is_ascii() {
            output.push(ch);
        } else {
            let _ = write!(output, "&#{};", ch as u32);
        }
    }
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
