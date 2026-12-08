use std::{collections::HashMap, fmt};

use crate::{
    ast::{AttributePart, DirectiveName as D, InlineKind, Node, NodeKind},
    error::{Result, mount_ordinal_limit},
    extend::{AttributeQuote, KeyConfig},
    lexer::{StructuralEligibility, Token, TokenKind},
    loader::CompileConfig,
    parser::StructuralSites,
    span::Span,
};

// A native loop hook inserts PHP immediately before the discovered directive.
// That separates it from any earlier word-adjacent spelling during Blade's
// statement pass. Use the planner's same matches to compile the active
// boundaries, leaving the stock program available for frames-off requests.
pub(super) fn framed_tokens(
    source: &str,
    eligibility: &StructuralEligibility,
    tokens: &[Token],
    nodes: &[Node],
) -> Option<Vec<Token>> {
    if eligibility.loop_moves.is_empty() {
        return None;
    }
    let mut boundaries = Vec::new();
    render_boundaries(nodes, &mut boundaries);
    // AST boundaries are nested. Sweep their openings and the relocation
    // endpoints together to identify the innermost response/capture at each.
    boundaries.sort_unstable_by_key(|(span, _)| (span.start, std::cmp::Reverse(span.end)));
    let mut endpoints = Vec::with_capacity(2 * eligibility.loop_moves.len());
    for (index, moved) in eligibility.loop_moves.iter().enumerate() {
        endpoints.push((tokens[moved.original].span.start, 2 * index));
        endpoints.push((moved.destination.start, 2 * index + 1));
    }
    endpoints.sort_unstable();
    let mut owners = vec![None; endpoints.len()];
    let mut active = Vec::new();
    let mut next = 0;
    for (at, index) in endpoints {
        while let Some(&(span, _)) = boundaries.get(next).filter(|(span, _)| span.start <= at) {
            while active
                .last()
                .is_some_and(|&i: &usize| boundaries[i].0.end <= span.start)
            {
                active.pop();
            }
            active.push(next);
            next += 1;
        }
        while active.last().is_some_and(|&i| boundaries[i].0.end <= at) {
            active.pop();
        }
        owners[index] = active.last().copied();
    }
    let mut originals = std::collections::HashSet::with_capacity(eligibility.loop_moves.len());
    let mut destinations = HashMap::<usize, Vec<Token>>::new();
    for (moved, pair) in eligibility.loop_moves.iter().zip(owners.as_chunks::<2>().0) {
        if pair[0] != pair[1] || pair[0].is_some_and(|i| !boundaries[i].1) {
            continue;
        }
        let mut token = tokens[moved.original].clone();
        if let TokenKind::Directive(_, Some(body)) = &mut token.kind {
            let Some(slice) =
                source.get(moved.destination.start as usize..moved.destination.end as usize)
            else {
                continue;
            };
            let Some((open, close)) = outer_directive_parens(slice) else {
                continue;
            };
            body.start = moved.destination.start + open as u32 + 1;
            body.end = moved.destination.start + close as u32;
        }
        originals.insert(moved.original);
        token.span = moved.destination;
        token.consumes_newline = true;
        destinations.entry(moved.text).or_default().push(token);
    }
    if originals.is_empty() {
        return None;
    }
    let mut framed = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        if let Some(mut inserts) = destinations.remove(&index) {
            inserts.sort_unstable_by_key(|token| token.span.start);
            let mut start = token.span.start;
            for insert in inserts {
                if start < insert.span.start {
                    framed.push(text_token(token.span.file, start, insert.span.start));
                }
                start = insert.span.end;
                framed.push(insert);
            }
            if start < token.span.end {
                framed.push(text_token(token.span.file, start, token.span.end));
            }
        } else if originals.contains(&index) {
            framed.push(text_token(
                token.span.file,
                token.span.start,
                token.span.end,
            ));
        } else {
            framed.push(token.clone());
        }
    }
    Some(framed)
}

fn outer_directive_parens(slice: &str) -> Option<(usize, usize)> {
    let bytes = slice.as_bytes();
    let mut at = 0;
    let mut open = None;
    let mut close = None;
    while at < bytes.len() {
        if bytes[at..].starts_with(b"{{--")
            && let Some(end) = slice[at + 4..].find("--}}")
        {
            at += 4 + end + 4;
            continue;
        }
        if bytes[at] == b'(' && open.is_none() {
            open = Some(at);
        } else if bytes[at] == b')' {
            close = Some(at);
        }
        at += 1;
    }
    let (open, close) = (open?, close?);
    (open < close).then_some((open, close))
}

// A move must stay in the same response. Inline region bodies and other
// captures still render stock bytes. The separately entered region response
// can use the framed body, including a region that was minted in a capture.
fn render_boundaries(nodes: &[Node], boundaries: &mut Vec<(Span, bool)>) {
    for node in nodes {
        match &node.kind {
            NodeKind::Region(region) => {
                boundaries.push((node.span, true));
                render_boundaries(&region.body, boundaries);
            }
            NodeKind::Component(component) => {
                boundaries.push((node.span, false));
                render_boundaries(&component.body, boundaries);
            }
            NodeKind::Slot(slot) => {
                boundaries.push((node.span, false));
                render_boundaries(&slot.body, boundaries);
            }
            NodeKind::Section { body, .. } => {
                boundaries.push((node.span, false));
                render_boundaries(body, boundaries);
            }
            NodeKind::PushIf(branches) => {
                boundaries.push((node.span, false));
                for branch in branches {
                    render_boundaries(&branch.body, boundaries);
                }
            }
            NodeKind::Block { kind, body, .. } => {
                if *kind != crate::ast::BlockKind::Once {
                    boundaries.push((node.span, false));
                }
                render_boundaries(body, boundaries);
            }
            NodeKind::While { body, .. } => render_boundaries(body, boundaries),
            NodeKind::Loop { body, empty, .. } => {
                render_boundaries(body, boundaries);
                if let Some(empty) = empty {
                    render_boundaries(empty, boundaries);
                }
            }
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    render_boundaries(&branch.body, boundaries);
                }
            }
            NodeKind::Switch { arms, .. } => {
                for arm in arms {
                    render_boundaries(&arm.body, boundaries);
                }
            }
            _ => {}
        }
    }
}

fn text_token(file: crate::span::FileId, start: u32, end: u32) -> Token {
    Token {
        span: Span::new(file, start, end),
        kind: TokenKind::Text,
        consumes_newline: false,
    }
}

pub(crate) fn opens(name: &D, args: bool) -> bool {
    use D::*;
    matches!(
        name,
        If | Unless
            | Error
            | Isset
            | Auth
            | Guest
            | Switch
            | Foreach
            | Forelse
            | While
            | For
            | Condition(_)
    ) || (*name == Empty && args)
}

#[cfg(feature = "structural")]
pub(crate) fn closer(name: &D) -> bool {
    use D::*;
    matches!(
        name,
        Endif
            | Endunless
            | Enderror
            | Endisset
            | Endempty
            | Endauth
            | Endguest
            | Endswitch
            | Endforeach
            | Endforelse
            | Endwhile
            | Endfor
            | EndCondition(_)
    )
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Placement {
    pub(crate) open: Option<Span>,
    pub(crate) close: Option<Span>,
    pub(crate) exit: Option<Span>,
    pub(crate) loop_open: Option<Span>,
    pub(crate) loop_tail: Option<Span>,
    pub(crate) mount: Option<u32>,
    pub(crate) close_tail: Option<CloseTail>,
}

/// A PHP close tag at a source splice can still consume caller literal bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseTail {
    Newline,
    Lf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "structural"), allow(dead_code))]
pub(crate) enum MarkerKind {
    Open,
    Close,
}

#[derive(Clone, Copy)]
pub(crate) struct LiteralMarker {
    pub(crate) span: Span,
    pub(crate) kind: MarkerKind,
    pub(crate) close_tail: Option<CloseTail>,
}

#[derive(Clone, Copy)]
struct TextEdit {
    span: Span,
    marker: Option<LiteralMarker>,
}

pub(crate) struct TextPlan {
    pub(crate) start: usize,
    edits: Vec<TextEdit>,
}

impl TextPlan {
    pub(crate) fn edits(&self) -> impl Iterator<Item = (Span, Option<LiteralMarker>)> + '_ {
        self.edits.iter().map(|edit| (edit.span, edit.marker))
    }
}

// Coordinates in the prepared source identify occurrences. Expansion appends
// each generated chunk at its own offset, even when diagnostic origins match.
#[derive(Default)]
pub(crate) struct StructuralPlan {
    sites: HashMap<Span, Placement>,
    text: HashMap<Span, Vec<KeyRecipe>>,
    text_edits: HashMap<Span, TextPlan>,
    tail_opens: HashMap<Span, Span>,
    body_closes: HashMap<Span, Span>,
    consumed_newlines: std::collections::HashSet<Span>,
}

pub(crate) struct KeyRecipe {
    pub(crate) span: Span,
    pub(crate) quote: AttributeQuote,
    pub(crate) parts: Vec<AttributePart>,
    pub(crate) repeats: usize,
}

impl fmt::Debug for StructuralPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StructuralPlan")
            .field("sites", &self.sites.len())
            .finish()
    }
}

impl StructuralPlan {
    pub(crate) fn is_empty(&self) -> bool {
        self.sites.is_empty()
            && self.text.is_empty()
            && self.text_edits.is_empty()
            && self.tail_opens.is_empty()
            && self.body_closes.is_empty()
            && self.consumed_newlines.is_empty()
    }

    pub(crate) fn has_markers(&self) -> bool {
        !self.text_edits.is_empty()
            || !self.tail_opens.is_empty()
            || !self.body_closes.is_empty()
            || self
                .sites
                .values()
                .any(|site| site.open.is_some() || site.close.is_some() || site.exit.is_some())
    }

    pub(crate) fn text(&self, node: &Node) -> &[KeyRecipe] {
        self.text.get(&node.span).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn text_edits(&self, node: &Node) -> Option<&TextPlan> {
        self.text_edits.get(&node.span)
    }

    pub(crate) fn tail_open(&self, branch: Span) -> Option<Span> {
        self.tail_opens.get(&branch).copied()
    }

    pub(crate) fn body_close(&self, anchor: Span) -> Option<Span> {
        self.body_closes.get(&anchor).copied()
    }

    pub(crate) fn placement(&self, node: &Node) -> Placement {
        self.sites.get(&node.span).copied().unwrap_or_default()
    }

    pub(crate) fn mount(&self, span: Span) -> Option<u32> {
        self.sites.get(&span)?.mount
    }

    pub(crate) fn consumes_newline(&self, node: &Node) -> bool {
        self.consumed_newlines.contains(&node.span)
    }
}

pub(super) struct Planner<'a> {
    sites: StructuralSites,
    tokens: &'a [Token],
    eligible: Vec<bool>,
    prefixes: std::collections::HashSet<Span>,
    suffixes: std::collections::HashSet<Span>,
    close_tails: HashMap<Span, CloseTail>,
    edits: Vec<TextEdit>,
    plan: StructuralPlan,
    keys: Option<&'a KeyConfig>,
    ordinal: u32,
    recipes: HashMap<u32, Vec<KeyRecipe>>,
    loop_hooks: Vec<bool>,
}

impl<'a> Planner<'a> {
    pub(super) fn new(
        tokens: &'a [Token],
        sites: StructuralSites,
        config: &'a CompileConfig,
        eligibility: StructuralEligibility,
    ) -> Self {
        let mut edits: Vec<_> = eligibility
            .literal_markers
            .into_iter()
            .map(|(at, marker)| TextEdit {
                span: Span::new(marker.span.file, at, at),
                marker: Some(marker),
            })
            .chain(
                eligibility
                    .removals
                    .into_iter()
                    .map(|span| TextEdit { span, marker: None }),
            )
            .collect();
        // Keep lexical order for writes at the same byte, e.g. the closer
        // followed by the opener in @endif2(x)@if2(x), then apply any deletion.
        edits.sort_by_key(|edit| (edit.span.start, edit.marker.is_none()));
        Self {
            sites,
            tokens,
            eligible: eligibility.directives,
            prefixes: tokens
                .iter()
                .zip(eligibility.prefixes)
                .filter_map(|(token, prefix)| prefix.then_some(token.span))
                .collect(),
            suffixes: tokens
                .iter()
                .zip(eligibility.suffixes)
                .filter_map(|(token, suffix)| suffix.then_some(token.span))
                .collect(),
            close_tails: eligibility.close_tails.into_iter().collect(),
            edits,
            plan: StructuralPlan::default(),
            keys: config.keys(),
            ordinal: 0,
            recipes: eligibility.recipes,
            loop_hooks: eligibility.loop_hooks,
        }
    }

    pub(super) fn visit(&mut self, node: &Node) {
        let identity = node.span;
        if matches!(node.kind, NodeKind::Text(_))
            && let Some(recipes) = self.recipes.remove(&identity.end)
        {
            self.plan.text.insert(identity, recipes);
        }
        if let NodeKind::Text(text) = &node.kind
            && text.len() <= (identity.end - identity.start) as usize
        {
            // The marker at a text token's end still belongs to that token.
            let first = self.edits.partition_point(|edit| {
                edit.span.start < identity.start
                    && (edit.marker.is_some() || edit.span.end <= identity.start)
            });
            let last = self.edits.partition_point(|edit| {
                edit.span.start < identity.end
                    || (edit.span.start == identity.end && edit.marker.is_some())
            });
            if first < last {
                // Verbatim text starts inside the token; ordinary and escaped
                // text end at the token boundary.
                let start = self
                    .tokens
                    .binary_search_by_key(&identity.start, |token| token.span.start)
                    .ok()
                    .and_then(|index| match self.tokens[index].kind {
                        crate::lexer::TokenKind::Verbatim(body) => Some(body.start as usize),
                        _ => None,
                    })
                    .unwrap_or(identity.end as usize - text.len());
                let kept: Vec<_> = self.edits[first..last]
                    .iter()
                    .filter(|edit| {
                        let before_open = edit.marker.is_some_and(|marker| {
                            marker.kind == MarkerKind::Open && edit.span.start == marker.span.start
                        });
                        (if before_open {
                            edit.span.start >= identity.start && edit.span.start < identity.end
                        } else {
                            edit.span.end > identity.start
                        }) && edit.span.end as usize >= start
                    })
                    .copied()
                    .collect();
                if !kept.is_empty() {
                    self.plan
                        .text_edits
                        .insert(identity, TextPlan { start, edits: kept });
                }
            }
        }
        let Some(site) = self.sites.remove(&identity) else {
            return;
        };
        let consumes_newline = self.tokens[site.end_token].consumes_newline
            || self.tokens[site.end_token + 1..]
                .iter()
                .take_while(|token| {
                    matches!(token.kind, TokenKind::Comment)
                        || (token.kind == TokenKind::Text && token.span.start == token.span.end)
                })
                .any(|token| token.consumes_newline);
        if consumes_newline {
            self.plan.consumed_newlines.insert(identity);
        }
        let opener = &self.tokens[site.opener];
        let eligible = |index: usize| self.eligible[index].then_some(self.tokens[index].span);
        let mut placement = match opener.kind {
            TokenKind::Directive(D::Break | D::Continue, _) => Placement {
                exit: eligible(site.opener),
                ..Placement::default()
            },
            TokenKind::Directive(ref name, raw) if site.closer.is_some() => Placement {
                open: if opens(name, raw.is_some()) {
                    eligible(site.opener)
                } else {
                    None
                },
                ..Placement::default()
            },
            _ => Placement::default(),
        };
        if let TokenKind::Directive(D::For | D::Foreach | D::Forelse | D::While, _) = opener.kind {
            let tail = if matches!(opener.kind, TokenKind::Directive(D::Forelse, _)) {
                site.transition
            } else {
                site.closer
            };
            [placement.loop_open, placement.loop_tail] = [Some(site.opener), tail].map(|index| {
                index
                    .filter(|&index| self.loop_hooks.get(index).copied().unwrap_or(false))
                    .map(|index| self.tokens[index].span)
            });
        }
        if self.prefixes.contains(&opener.span) {
            placement.open = Some(opener.span);
        }
        let closer = site.closer.map(|i| self.tokens[i].span);
        let suffix = |span| self.suffixes.contains(&span).then_some(span);
        placement.close = closer.and_then(suffix);
        let mut tail = |anchor, next: Option<Span>| {
            if let Some(span) = next.filter(|span| self.prefixes.contains(span)) {
                self.plan.tail_opens.insert(anchor, span);
            }
        };
        let mut body_close = |anchor, span| {
            if let Some(span) = suffix(span) {
                self.plan.body_closes.insert(anchor, span);
            }
        };
        // Prefixes before a branch or closer run in the preceding body.
        // Suffixes after a branch header run only in the selected branch.
        match &node.kind {
            NodeKind::Conditional(branches) => {
                for (index, branch) in branches.iter().enumerate() {
                    tail(
                        branch.span,
                        branches.get(index + 1).map(|next| next.span).or(closer),
                    );
                    body_close(branch.span, branch.span);
                }
            }
            NodeKind::Switch { arms, .. } => {
                for (index, arm) in arms.iter().enumerate() {
                    tail(
                        arm.span,
                        arms.get(index + 1).map(|next| next.span).or(closer),
                    );
                    body_close(arm.span, arm.span);
                }
            }
            NodeKind::While { .. } | NodeKind::Loop { .. } => tail(identity, closer),
            NodeKind::Block {
                kind: crate::ast::BlockKind::Once,
                ..
            } => {
                tail(identity, closer);
                body_close(identity, opener.span);
            }
            _ if closer.is_none() => placement.close = suffix(opener.span),
            // Section, stack, component and other capture bodies are kept
            // marker-free until the capture can preserve out-of-band sites.
            _ => {}
        }
        placement.close_tail = placement
            .close
            .and_then(|span| self.close_tails.get(&span).copied());
        if placement.open.is_some()
            || placement.close.is_some()
            || placement.exit.is_some()
            || placement.loop_open.is_some()
            || placement.loop_tail.is_some()
        {
            self.plan.sites.insert(identity, placement);
        }
    }

    pub(super) fn after(&mut self, node: &Node) -> Result<()> {
        let Some(keys) = self.keys else {
            return Ok(());
        };
        let selected = match &node.kind {
            NodeKind::Inline {
                kind: InlineKind::Custom(name),
                ..
            } => keys.selection.directives.contains(name) && keys.functions.contains(name),
            NodeKind::Component(component) => {
                component.name != "dynamic-component" && keys.selected_prefix(&component.name)
            }
            _ => false,
        };
        if selected {
            let ordinal = self.ordinal;
            self.ordinal = ordinal
                .checked_add(1)
                .ok_or_else(|| mount_ordinal_limit(node.span))?;
            self.plan.sites.entry(node.span).or_default().mount = Some(ordinal);
        }
        Ok(())
    }

    pub(super) fn finish(self) -> StructuralPlan {
        debug_assert!(
            self.sites.is_empty(),
            "unvisited structural sites: {:?}",
            self.sites
        );
        self.plan
    }
}

#[cfg(all(test, feature = "structural"))]
mod tests {
    use std::sync::Arc;

    use crate::{
        compile::Program,
        engine::{Environment, Limits, RenderBudget, RequestContext},
        error::Result,
        extend::{StructuralInstrumentation, StructuralRender},
        lexer::{DirectiveTable, Mode, lex},
        loader::{CompileConfig, Loader, Source},
        region::Registration,
        span::FileId,
    };

    #[test]
    fn a_prepared_conditional_with_adjacent_text_renders_exactly_x() -> Result<()> {
        // A prepared closing token can sit directly against rendered text.
        // Native marker discovery still skips the word-adjacent closer.
        const PREPARED: &str = "@if(true)X@endif";
        struct Prepared;
        impl Loader for Prepared {
            fn load(&self, name: &str) -> Result<Source> {
                Ok(Source::new(name, PREPARED))
            }

            fn compile_with_config(
                &self,
                _: &Source,
                file: FileId,
                config: &CompileConfig,
                _: &mut dyn FnMut() -> Result<Program>,
            ) -> Result<Arc<Program>> {
                let mut directives = DirectiveTable::new();
                directives.compile_config = config.clone();
                let mut tokens = lex(file, "@if(true)X @endif", &directives, Mode::Template).tokens;
                tokens[1].span.end -= 1;
                tokens[2].span.start -= 1;
                tokens[2].span.end -= 1;
                Program::compile_tokens(file, PREPARED, &directives, &tokens, Default::default())
                    .map(Arc::new)
            }
        }

        let env = Environment::builder(Prepared)
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("prepared.markers", "1"))
                    .markers("<!--open-->", "<!--close-->"),
            )?
            .build();
        assert_eq!(env.render("prepared", Default::default())?, "X");
        let request = RequestContext::default().with_budget(
            RenderBudget::new(Limits::default())
                .with_extension(StructuralRender::new().markers(true)),
        );
        assert_eq!(
            crate::engine::__adapter_finalize_response(env.__adapter_prepare_response(
                "prepared",
                [Default::default()],
                &request,
                None
            )?)
            .into_response_bytes(),
            b"<!--open-->X"
        );
        Ok(())
    }
}

#[cfg(all(test, feature = "structural", feature = "derive"))]
#[path = "structural/native_batch.rs"]
mod batch;
