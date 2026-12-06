use std::{collections::HashMap, fmt};

use crate::{
    ast::{AttributePart, DirectiveName as D, InlineKind, Node, NodeKind},
    error::{Error, ErrorKind, Result},
    extend::{AttributeQuote, KeyConfig},
    lexer::{Token, TokenKind},
    loader::CompileConfig,
    parser::StructuralSites,
    span::Span,
};

fn opens(name: &D, args: bool) -> bool {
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
}

impl Placement {
    pub(crate) const EMPTY: Self = Self {
        open: None,
        close: None,
        exit: None,
        loop_open: None,
        loop_tail: None,
        mount: None,
    };
}

// Coordinates in the prepared source identify occurrences. Expansion appends
// each generated chunk at its own offset, even when diagnostic origins match.
#[derive(Default)]
pub(crate) struct StructuralPlan {
    placements: HashMap<Span, Placement>,
    has_markers: bool,
    literal_closers: HashMap<Span, Vec<Span>>,
    text: HashMap<Span, Vec<KeyRecipe>>,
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
            .field("sites", &self.placements.len())
            .field("key_text_sites", &self.text.len())
            .finish()
    }
}

impl StructuralPlan {
    pub(crate) fn has_markers(&self) -> bool {
        self.has_markers
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.placements.is_empty() && self.literal_closers.is_empty() && self.text.is_empty()
    }

    pub(crate) fn placement(&self, node: &Node) -> &Placement {
        self.placements.get(&node.span).unwrap_or(&Placement::EMPTY)
    }

    pub(crate) fn literal_closers(&self, node: &Node) -> &[Span] {
        self.literal_closers
            .get(&node.span)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn text(&self, node: &Node) -> &[KeyRecipe] {
        self.text.get(&node.span).map_or(&[], Vec::as_slice)
    }
}

pub(super) struct Planner<'a> {
    sites: StructuralSites,
    tokens: &'a [Token],
    eligible: Vec<bool>,
    literal_closers: Vec<Span>,
    plan: StructuralPlan,
    markers: bool,
    keys: Option<&'a KeyConfig>,
    ordinal: u32,
    recipes: Vec<Option<Vec<KeyRecipe>>>,
}

impl<'a> Planner<'a> {
    pub(super) fn new(
        source: &str,
        tokens: &'a [Token],
        sites: StructuralSites,
        config: &'a CompileConfig,
    ) -> Self {
        let (eligible, mut literal_closers) = if sites.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let eligibility = crate::lexer::structural_eligibility(source, tokens);
            (eligibility.directives, eligibility.literal_closers)
        };
        let markers = config.markers().is_some();
        if markers {
            literal_closers.sort_unstable_by_key(|span| span.start);
        } else {
            literal_closers.clear();
        }
        let keys = config.keys();
        let recipes = keys
            .and_then(|keys| recipes(source, tokens, keys))
            .unwrap_or_default();
        Self {
            sites,
            tokens,
            eligible,
            literal_closers,
            plan: StructuralPlan::default(),
            markers,
            keys,
            ordinal: 0,
            recipes,
        }
    }

    pub(super) fn visit(&mut self, node: &Node) {
        let identity = node.span;
        if let NodeKind::Text(text) = &node.kind {
            // Escapes, raw blocks and synthetic separators cannot own literal
            // matches. Those matches were discovered only in lexer text.
            let first = self
                .literal_closers
                .partition_point(|span| span.start < identity.start);
            let last = self
                .literal_closers
                .partition_point(|span| span.start < identity.end);
            if first < last && text.len() <= (identity.end - identity.start) as usize {
                self.plan.has_markers = true;
                self.plan
                    .literal_closers
                    .insert(identity, self.literal_closers[first..last].to_vec());
            }
        }
        let Some(site) = self.sites.remove(&identity) else {
            return;
        };
        let opener = &self.tokens[site.opener];
        if opener.span.cover(node.span) != opener.span && node.span.cover(opener.span) != node.span
        {
            return;
        }
        if matches!(node.kind, NodeKind::Text(_))
            && let Some(recipes) = self.recipes.get_mut(site.opener).and_then(Option::take)
        {
            self.plan.text.insert(identity, recipes);
        }
        let eligible = |index: usize| self.eligible[index].then_some(self.tokens[index].span);
        let mut placement = Placement::default();
        if let TokenKind::Directive(ref name, raw) = opener.kind {
            if self.markers {
                if matches!(name, D::Break | D::Continue) {
                    placement.exit = eligible(site.opener);
                } else if site.closer.is_some() {
                    placement.open = opens(name, raw.is_some())
                        .then(|| eligible(site.opener))
                        .flatten();
                    placement.close = site.closer.and_then(eligible);
                }
            }
            if self.keys.is_some() && matches!(name, D::For | D::Foreach | D::Forelse | D::While) {
                placement.loop_open = eligible(site.opener);
                placement.loop_tail = if *name == D::Forelse {
                    site.transition
                } else {
                    site.closer
                }
                .and_then(eligible);
            }
        }
        self.plan.has_markers |=
            placement.open.is_some() || placement.close.is_some() || placement.exit.is_some();
        if placement.open.is_some()
            || placement.close.is_some()
            || placement.exit.is_some()
            || placement.loop_open.is_some()
            || placement.loop_tail.is_some()
        {
            self.plan.placements.insert(identity, placement);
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
                .ok_or_else(|| Error::new(ErrorKind::Limit, "mount ordinal overflow", node.span))?;
            self.plan.placements.entry(node.span).or_default().mount = Some(ordinal);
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

// Build the logical compiler input in lexer order so expansion storage offsets
// do not rearrange authoring sites. Component openers are already lowered by
// this stage in Blade, so they contribute neither recipe definitions nor sites.
fn recipes(
    source: &str,
    tokens: &[Token],
    keys: &KeyConfig,
) -> Option<Vec<Option<Vec<KeyRecipe>>>> {
    let name = keys.selection.attribute.as_deref()?;
    let mut logical = String::new();
    let mut ranges = Vec::with_capacity(tokens.len());
    for token in tokens {
        let start = logical.len();
        if matches!(
            token.kind,
            TokenKind::Tag(_)
                | TokenKind::Verbatim(_)
                | TokenKind::Code(_)
                | TokenKind::Php(_)
                | TokenKind::RawPhp(_)
        ) {
            logical.push('\0');
        } else if token.kind != TokenKind::Comment {
            logical.push_str(token.span.slice(source)?);
        }
        ranges.push(start..logical.len());
    }
    let mut spellings = HashMap::new();
    let mut candidates = Vec::new();
    let mut search_end = 0;
    for (start, _) in logical.match_indices(name) {
        let Some((end, quote, inner)) = quoted_assignment(logical.as_bytes(), start + name.len())
        else {
            continue;
        };
        let spelling = &logical[start..end];
        candidates.push((start, end, quote, inner));
        if start > 0 && start >= search_end && native_space(logical.as_bytes()[start - 1]) {
            *spellings.entry(spelling).or_insert(0usize) += 1;
            search_end = end;
        }
    }
    let mut by_token: Vec<Option<Vec<KeyRecipe>>> = (0..tokens.len()).map(|_| None).collect();
    for (start, end, quote, inner) in candidates {
        let Some(&repeats) = spellings.get(&logical[start..end]) else {
            continue;
        };
        let token_index = ranges.partition_point(|range| range.end <= start);
        let token = &tokens[token_index];
        if !matches!(token.kind, TokenKind::Text | TokenKind::Escaped { .. }) {
            continue;
        }
        let at = token.span.start + (start - ranges[token_index].start) as u32;
        // Expanded chunks can be stored in different places. The insertion is
        // always in the token containing the spelling's first byte.
        let tail = ranges.partition_point(|range| range.end < end);
        let tail_span = tokens[tail].span;
        let end_at = tail_span.start + (end - ranges[tail].start) as u32;
        let span = Span::new(token.span.file, at, end_at.max(at));
        let parts = if quote == AttributeQuote::Double {
            recipe_parts(&logical[inner..end - 1], inner, source, tokens, &ranges)
        } else {
            Vec::new()
        };
        by_token[token_index]
            .get_or_insert_with(Vec::new)
            .push(KeyRecipe {
                span,
                quote,
                parts,
                repeats,
            });
    }
    for recipes in by_token.iter_mut().flatten() {
        recipes.sort_by_key(|recipe| recipe.span.start);
    }
    Some(by_token)
}

fn native_space(byte: u8) -> bool {
    matches!(byte, b' ' | 9..=13)
}

fn quoted_assignment(text: &[u8], mut at: usize) -> Option<(usize, AttributeQuote, usize)> {
    let skip_space = |at: &mut usize| {
        while text.get(*at).is_some_and(|&byte| native_space(byte)) {
            *at += 1;
        }
    };
    skip_space(&mut at);
    if text.get(at) != Some(&b'=') {
        return None;
    }
    at += 1;
    skip_space(&mut at);
    let quote = *text.get(at)?;
    let kind = match quote {
        b'"' => AttributeQuote::Double,
        b'\'' => AttributeQuote::Single,
        _ => return None,
    };
    at += 1;
    let inner = at;
    while let Some(&byte) = text.get(at) {
        match byte {
            _ if byte == quote => return Some((at + 1, kind, inner)),
            0 => return None,
            b'\\' => {
                if matches!(text.get(at + 1), Some(b'\n' | 0) | None) {
                    return None;
                }
                at += 2;
            }
            _ => at += 1,
        }
    }
    None
}

fn recipe_parts(
    text: &str,
    start: usize,
    source: &str,
    tokens: &[Token],
    ranges: &[std::ops::Range<usize>],
) -> Vec<AttributePart> {
    let mut parts = Vec::new();
    let mut cursor = 0;
    let end = start + text.len();
    let first = ranges.partition_point(|range| range.end <= start);
    for (range, token) in ranges[first..].iter().zip(&tokens[first..]) {
        if range.start >= end {
            break;
        }
        if range.start < start || range.end > end {
            continue;
        }
        let part = match token.kind {
            TokenKind::Echo(kind, span) => crate::syntax::parse_echo_expression(source, span)
                .ok()
                .map(|expr| AttributePart::Echo(kind, expr)),
            TokenKind::Escaped {
                head,
                arguments: None,
            } => head
                .slice(source)
                .filter(|text| crate::lexer::echo_delimiters(text.as_bytes()).is_some())
                .map(|text| AttributePart::Text(text.to_owned())),
            _ => None,
        };
        if let Some(part) = part {
            let offset = range.start - start;
            if offset > cursor {
                parts.push(AttributePart::Text(text[cursor..offset].to_owned()));
            }
            let is_echo = matches!(part, AttributePart::Echo(..));
            parts.push(part);
            cursor = range.end - start;
            if is_echo {
                // Blade doubles one following LF or CRLF because a PHP close tag
                // normally eats the first copy. Livewire rewrites the close tag
                // into string concatenation, so both copies survive in the key.
                let following = &text[cursor..];
                if following.starts_with("\r\n") {
                    parts.push(AttributePart::Text("\r\n".into()));
                } else if following.starts_with('\n') {
                    parts.push(AttributePart::Text("\n".into()));
                }
            }
        }
    }
    if cursor < text.len() {
        parts.push(AttributePart::Text(text[cursor..].to_owned()));
    }
    parts
}

#[cfg(test)]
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
        // Raw Blade discovery separately requires a non-word boundary.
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
                Program::compile_tokens(file, PREPARED, &directives, &tokens).map(Arc::new)
            }
        }

        let env = Environment::builder(Prepared)
            .structural_instrumentation(
                StructuralInstrumentation::new(Registration::new("prepared.markers", "1"))
                    .markers("<!--open-->", "<!--close-->"),
            )?
            .build();
        assert_eq!(env.render("prepared", Default::default())?, "X");
        let request = RequestContext {
            budget: Some(
                RenderBudget::new(Limits::default())
                    .with_extension(StructuralRender::new().markers(true)),
            ),
            ..RequestContext::default()
        };
        assert_eq!(
            env.render_layers("prepared", [Default::default()], &request, None)?,
            "<!--open-->X<!--close-->"
        );
        Ok(())
    }
}
