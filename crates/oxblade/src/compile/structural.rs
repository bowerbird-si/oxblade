use std::{collections::HashMap, fmt};

use crate::{
    ast::{DirectiveName as D, Node, NodeKind},
    lexer::{Token, TokenKind, newline_len},
    parser::StructuralSites,
    span::Span,
};

pub(crate) fn site(name: &D, args: bool) -> bool {
    opens(name, args)
        || matches!(
            name,
            D::UnlessCondition(_)
                | D::HasSection
                | D::SectionMissing
                | D::HasStack
                | D::Break
                | D::Continue
        )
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkerKind {
    Open,
    Close,
}

#[derive(Clone, Copy)]
pub(crate) struct LiteralMarker {
    pub(crate) span: Span,
    pub(crate) kind: MarkerKind,
    pub(crate) relocated_from: Option<Span>,
}

#[derive(Clone, Copy)]
pub(crate) struct TextEdit {
    pub(crate) span: Span,
    pub(crate) marker: Option<(MarkerKind, Span)>,
}

// Coordinates in the prepared source identify occurrences. Expansion appends
// each generated chunk at its own offset, even when diagnostic origins match.
#[derive(Default)]
pub(crate) struct StructuralPlan {
    sites: HashMap<Span, Placement>,
    text_edits: HashMap<Span, Vec<TextEdit>>,
    open_prefixes: HashMap<Span, String>,
    close_prefixes: HashMap<Span, String>,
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
        self.sites.is_empty() && self.text_edits.is_empty()
    }

    pub(crate) fn text_edits(&self, node: &Node) -> &[TextEdit] {
        self.text_edits.get(&node.span).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn open_prefix(&self, node: &Node) -> Option<&str> {
        self.open_prefixes.get(&node.span).map(String::as_str)
    }

    pub(crate) fn close_prefix(&self, node: &Node) -> Option<&str> {
        self.close_prefixes.get(&node.span).map(String::as_str)
    }

    pub(crate) fn placement(&self, node: &Node) -> Placement {
        self.sites.get(&node.span).copied().unwrap_or_default()
    }
}

pub(super) struct Planner<'a> {
    sites: StructuralSites,
    tokens: &'a [Token],
    eligible: Vec<bool>,
    edits: Vec<TextEdit>,
    relocated_opens: HashMap<Span, (Span, String)>,
    relocated_closes: HashMap<Span, String>,
    plan: StructuralPlan,
}

impl<'a> Planner<'a> {
    pub(super) fn new(source: &str, tokens: &'a [Token], sites: StructuralSites) -> Self {
        let mut edits = Vec::new();
        let mut relocated_opens = HashMap::new();
        let mut relocated_closes = HashMap::new();
        let eligible = if sites.is_empty() {
            Vec::new()
        } else {
            let eligibility = crate::lexer::structural_eligibility(source, tokens);
            edits.extend(
                eligibility
                    .removals
                    .into_iter()
                    .map(|span| TextEdit { span, marker: None }),
            );
            for marker in eligibility.literal_markers {
                if marker.kind == MarkerKind::Open
                    && let Some(from) = marker.relocated_from
                    && let Some(prefix) = literal_open_prefix(source, tokens, from, marker.span)
                {
                    relocated_opens.insert(from, (marker.span, prefix));
                    let start = tokens.partition_point(|token| token.span.end <= from.end);
                    for token in &tokens[start..] {
                        if token.kind == TokenKind::Comment {
                            continue;
                        }
                        let trim_at = marker.span.end.max(token.span.start);
                        let trim_past = token
                            .span
                            .slice(source)
                            .and_then(|text| {
                                text.as_bytes().get((trim_at - token.span.start) as usize..)
                            })
                            .map_or(trim_at, |tail| trim_at + newline_len(tail) as u32);
                        if matches!(token.kind, TokenKind::Text | TokenKind::Verbatim(_))
                            && token.span.start < trim_past
                        {
                            edits.push(TextEdit {
                                span: Span::new(
                                    token.span.file,
                                    token.span.start,
                                    token.span.end.min(trim_past),
                                ),
                                marker: None,
                            });
                        }
                        if token.span.end > marker.span.end
                            || (token.span.start >= marker.span.end
                                && token.kind != TokenKind::Text)
                        {
                            break;
                        }
                    }
                } else {
                    edits.push(TextEdit {
                        span: Span::new(marker.span.file, marker.span.end, marker.span.end),
                        marker: Some((marker.kind, marker.span)),
                    });
                }
            }
            for (earlier, parsed) in eligibility.earlier_closers {
                if let Some(suffix) =
                    literal_close_prefix(source, tokens, earlier, parsed, &mut edits)
                {
                    relocated_closes.insert(parsed, suffix);
                }
            }
            eligibility.directives
        };
        // At the same byte, a marker comes before a following deletion.
        edits.sort_unstable_by_key(|edit| (edit.span.start, edit.marker.is_none()));
        Self {
            sites,
            tokens,
            eligible,
            edits,
            relocated_opens,
            relocated_closes,
            plan: StructuralPlan::default(),
        }
    }

    pub(super) fn visit(&mut self, node: &Node) {
        let identity = node.span;
        if let NodeKind::Text(text) = &node.kind
            && text.len() <= (identity.end - identity.start) as usize
        {
            let start = identity.end as usize - text.len();
            // The marker at a text token's end still belongs to that token.
            let first = self.edits.partition_point(|edit| {
                edit.span.start < identity.start
                    && (edit.marker.is_some() || edit.span.end <= identity.start)
            });
            let last = self.edits.partition_point(|edit| {
                edit.span.start < identity.end
                    || (edit.span.start == identity.end && edit.marker.is_some())
            });
            let kept: Vec<_> = self.edits[first..last]
                .iter()
                .filter(|edit| edit.span.end > identity.start && edit.span.end as usize >= start)
                .copied()
                .collect();
            if !kept.is_empty() {
                self.plan.text_edits.insert(identity, kept);
            }
        }
        let Some(site) = self.sites.remove(&identity) else {
            return;
        };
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
                close: site.closer.and_then(eligible),
                exit: None,
            },
            _ => return,
        };
        if let Some((span, prefix)) = self.relocated_opens.remove(&opener.span) {
            placement.open = Some(span);
            self.plan.open_prefixes.insert(identity, prefix);
        }
        if let Some(suffix) = placement
            .close
            .and_then(|span| self.relocated_closes.remove(&span))
        {
            self.plan.close_prefixes.insert(identity, suffix);
        }
        if placement.open.is_some() || placement.close.is_some() || placement.exit.is_some() {
            self.plan.sites.insert(identity, placement);
        }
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

#[cfg(test)]
fn relocated_boundaries<'a>(
    tokens: &'a [Token],
    eligibility: &'a crate::lexer::StructuralEligibility,
) -> impl Iterator<Item = (MarkerKind, bool)> + 'a {
    eligibility
        .literal_markers
        .iter()
        .filter_map(|marker| {
            let from = marker.relocated_from?;
            Some((
                marker.kind,
                has_execution_between(tokens, from, marker.span),
            ))
        })
        .chain(
            eligibility
                .earlier_closers
                .iter()
                .map(|&(earlier, parsed)| {
                    (
                        MarkerKind::Close,
                        has_execution_between(tokens, earlier, parsed),
                    )
                }),
        )
}

#[cfg(test)]
fn has_execution_between(tokens: &[Token], from: Span, to: Span) -> bool {
    tokens
        .iter()
        .skip_while(|token| token.span.end <= from.end)
        .take_while(|token| token.span.start < to.start)
        .any(|token| {
            matches!(
                token.kind,
                TokenKind::Directive(..)
                    | TokenKind::Tag(_)
                    | TokenKind::Echo(..)
                    | TokenKind::Php(_)
                    | TokenKind::RawPhp(_)
                    | TokenKind::Code(_)
            )
        })
}

// A prefix containing only literals can be emitted before the parsed
// opener without changing when any expression or directive executes.
fn literal_open_prefix(source: &str, tokens: &[Token], from: Span, to: Span) -> Option<String> {
    let mut prefix = from.slice(source)?.to_owned();
    let start = tokens.partition_point(|token| token.span.end <= from.end);
    for token in &tokens[start..] {
        if token.span.start > to.start {
            break;
        }
        match token.kind {
            TokenKind::Text => {
                let between = Span::new(from.file, token.span.start, token.span.end.min(to.start));
                prefix.push_str(between.slice(source)?);
            }
            TokenKind::Verbatim(body) => prefix.push_str(body.slice(source)?),
            TokenKind::Comment => {}
            _ => return None,
        }
    }
    Some(prefix)
}

// A marker after the later closer stops Blade's statement match at the name.
// That can let Blade compile an earlier, word-adjacent spelling. Move only
// literal bytes across the parsed closer, never expressions or directives.
fn literal_close_prefix(
    source: &str,
    tokens: &[Token],
    earlier: Span,
    parsed: Span,
    edits: &mut Vec<TextEdit>,
) -> Option<String> {
    let start = tokens.partition_point(|token| token.span.end <= earlier.start);
    let end = tokens.partition_point(|token| token.span.start < parsed.start);
    let between = &tokens[start..end];
    let mut prefix = String::new();
    for token in between {
        match token.kind {
            TokenKind::Text => {
                let range = Span::new(
                    earlier.file,
                    token.span.start.max(earlier.end),
                    token.span.end,
                );
                prefix.push_str(range.slice(source)?);
            }
            TokenKind::Verbatim(body) => prefix.push_str(body.slice(source)?),
            TokenKind::Comment => {}
            _ => return None,
        }
    }
    drop(prefix.drain(..newline_len(prefix.as_bytes())));
    prefix.push_str(parsed.slice(source)?);
    for token in between {
        if matches!(token.kind, TokenKind::Text | TokenKind::Verbatim(_)) {
            edits.push(TextEdit {
                span: Span::new(
                    earlier.file,
                    token.span.start.max(earlier.start),
                    token.span.end,
                ),
                marker: None,
            });
        }
    }
    Some(prefix)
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
    fn relocation_excludes_only_intervening_execution() {
        use super::MarkerKind::{Close, Open};

        for (source, expected) in [
            (
                "X@if(false){{ 'Y' }}|@if(false)Z @endif",
                Some((Open, true)),
            ),
            (
                "X@if(test()){{ probe() }}|@if(test())Z @endif",
                Some((Open, true)),
            ),
            ("X@if(false)Y|@if(false)Z @endif", Some((Open, false))),
            (
                "X@if(false){{-- hidden --}}@if(false)@endif",
                Some((Open, false)),
            ),
            ("@if(true)@endif{{-- c --}}@if(true)@endif", None),
            ("@if(true){{ 'Y' }}@if(true)@endif @endif", None),
            (
                "@if(false)X@endif|{{ probe() }} @endif Z",
                Some((Close, true)),
            ),
            ("@if(false)X@endif| @endif Z", Some((Close, false))),
            (
                "@if(false)X@endif| @endif{{--c--}}\nZ",
                Some((Close, false)),
            ),
            ("@if(false)X@endif{{--c--}}| @endif", Some((Close, false))),
            ("@if(false){{ probe() }} @endif Z", None),
        ] {
            let lexed = lex(FileId(0), source, &DirectiveTable::new(), Mode::Template);
            assert!(lexed.errors.is_empty(), "{source}");
            let placement = crate::lexer::structural_eligibility(source, &lexed.tokens);
            assert!(
                super::relocated_boundaries(&lexed.tokens, &placement).eq(expected),
                "{source}"
            );
        }

        // Test the token predicate separately: if the opener sites differ,
        // a real directive/condition in that span counts, not its spelling.
        for between in ["@if(true)@endif", "@include('child')", "{{ 'Y' }}"] {
            let source = format!("@if(false){between}@if(false)");
            let tokens = lex(FileId(0), &source, &DirectiveTable::new(), Mode::Template).tokens;
            assert!(super::has_execution_between(
                &tokens,
                tokens[0].span,
                tokens[tokens.len() - 1].span,
            ));
        }
    }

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
            "<!--open-->X"
        );
        Ok(())
    }
}
