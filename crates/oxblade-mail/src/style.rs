use std::{collections::HashMap, fmt::Write, rc::Rc, sync::LazyLock};

use cssparser::{Delimiter, ParseError, Parser, Token};
use dom_query::{Document, Matcher};
use indexmap::IndexMap;
use regex::Regex;

use crate::{LimitExceeded, html::Output};

type Specificity = (usize, usize, usize);

struct Rule<'a> {
    selector: Matcher,
    specificity: Specificity,
    order: usize,
    declarations: Rc<[Declaration<'a>]>,
    selector_len: usize,
}

#[derive(Clone, Copy)]
struct Declaration<'a> {
    name: &'a str,
    value: &'a str,
    important: bool,
}

pub(crate) fn inline(document: &Document, theme: &str, limit: usize) -> Result<(), LimitExceeded> {
    let mut work = limit.saturating_mul(16);
    spend(&mut work, theme.len())?;
    let mut embedded = String::new();
    for style in document.select("style").nodes() {
        let text = style.text();
        spend(&mut work, text.len().saturating_add(1))?;
        embedded.push_str(&text);
        embedded.push('\n');
    }
    let embedded = clean_css(&embedded);
    let theme = clean_css(theme);
    let mut rules = Vec::new();
    read_rules(&embedded, &mut rules);
    read_rules(&theme, &mut rules);
    // Laravel counts the source order anew for the theme and sorts both
    // stylesheets together, retaining their order when the keys are equal.
    rules.sort_by_key(|rule| (rule.specificity, rule.order));

    let mut styles = HashMap::new();
    for rule in rules {
        spend(
            &mut work,
            document.tree.len().saturating_mul(rule.selector_len),
        )?;
        for node in document.select_matcher(&rule.selector).nodes() {
            let properties = styles.entry(node.id).or_insert_with(IndexMap::new);
            for &declaration in rule.declarations.iter() {
                spend(
                    &mut work,
                    declaration
                        .name
                        .len()
                        .saturating_add(declaration.value.len())
                        .saturating_add(4),
                )?;
                if properties
                    .get(declaration.name)
                    .is_some_and(|prior: &Declaration<'_>| {
                        prior.important && !declaration.important
                    })
                {
                    continue;
                }
                // A winning declaration moves to this rule's position in the
                // output. Updating an existing map value would leave it in place.
                properties.shift_remove(declaration.name);
                properties.insert(declaration.name, declaration);
            }
        }
    }

    let mut style_bytes = limit;
    for (node_id, mut properties) in styles {
        let Some(node) = document.tree.get(&node_id) else {
            continue;
        };
        let existing = node.attr("style").unwrap_or_default();
        let existing = clean_css(&existing);
        let mut inline_properties = IndexMap::new();
        for declaration in declarations(&existing) {
            properties.shift_remove(declaration.name);
            inline_properties.insert(declaration.name, declaration);
        }

        let mut style = Output::new(style_bytes);
        for declaration in properties.values().chain(inline_properties.values()) {
            if !style.text.is_empty() {
                style.write_char(' ').map_err(|_| LimitExceeded)?;
            }
            write!(style, "{}: {};", declaration.name, declaration.value)
                .map_err(|_| LimitExceeded)?;
        }
        spend(&mut style_bytes, style.text.len())?;
        node.set_attr("style", &style.text);
    }
    Ok(())
}

fn spend(remaining: &mut usize, amount: usize) -> Result<(), LimitExceeded> {
    *remaining = remaining.checked_sub(amount).ok_or(LimitExceeded)?;
    Ok(())
}

fn read_rules<'a>(css: &'a str, rules: &mut Vec<Rule<'a>>) {
    let mut parser = Parser::new(css);
    let mut order = 0;
    while !parser.is_exhausted() {
        let prelude = parser
            .parse_until_before(Delimiter::CurlyBracketBlock | Delimiter::Semicolon, consume)
            .unwrap_or_default()
            .trim();
        let Ok(delimiter) = parser.next() else {
            break;
        };
        if !matches!(delimiter, Token::CurlyBracketBlock) {
            continue;
        }
        let block = parser.parse_nested_block(consume).unwrap_or_default();
        if prelude.starts_with('@') {
            continue;
        }

        let properties: Rc<[_]> = declarations(block).into();
        if !properties.is_empty() {
            for source in prelude.split(',').map(str::trim) {
                if let Ok(selector) = Matcher::new(source) {
                    rules.push(Rule {
                        selector,
                        specificity: specificity(source),
                        order,
                        declarations: Rc::clone(&properties),
                        selector_len: source.len(),
                    });
                }
            }
        }
        order += 1;
    }
}

fn declarations(css: &str) -> Vec<Declaration<'_>> {
    let mut parser = Parser::new(css);
    let mut declarations = Vec::new();
    while !parser.is_exhausted() {
        let property = parser
            .parse_until_before(Delimiter::Semicolon, consume)
            .unwrap_or_default();
        let _ = parser.next();
        if let Some((name, value)) = property.split_once(':') {
            let (name, value) = (name.trim(), value.trim());
            if !name.is_empty() && !value.is_empty() {
                declarations.push(Declaration {
                    name,
                    value,
                    important: value.to_ascii_lowercase().contains("!important"),
                });
            }
        }
    }
    declarations
}

fn consume<'i>(parser: &mut Parser<'i>) -> Result<&'i str, ParseError<()>> {
    let start = parser.position();
    while parser.next_including_whitespace_and_comments().is_ok() {}
    Ok(parser.slice_from(start))
}

fn clean_css(css: &str) -> String {
    static COMMENTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\*.*?\*/").unwrap());
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:\s{2,})").unwrap());
    let css = css
        .replace(['\n', '\r'], "")
        .replace('\t', " ")
        .replace('"', "'");
    let css = COMMENTS.replace_all(&css, "");
    SPACES.replace_all(&css, " ").into_owned()
}

fn specificity(selector: &str) -> Specificity {
    // The PHP inliner assigns specificity by counting syntax in the selector.
    // In particular, :not() itself and its type arguments add no weight.
    static CLASS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i-u)\.\w+|\[\w+|:(?:link|visited|active|hover|focus|lang|target|",
            r"enabled|disabled|checked|indeterminate|root|nth-child|nth-last-child|",
            r"nth-of-type|nth-last-of-type|first-child|last-child|first-of-type|",
            r"last-of-type|only-child|only-of-type|empty|contains)",
        ))
        .unwrap()
    });
    static TYPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i-u)(^|[\s+>~]+)\w+|:{1,2}(?:after|before|first-letter|first-line|selection)",
        )
        .unwrap()
    });
    (
        selector.bytes().filter(|&byte| byte == b'#').count(),
        CLASS.find_iter(selector).count(),
        TYPE.find_iter(selector).count(),
    )
}
