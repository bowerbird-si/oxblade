use std::{collections::HashMap, fmt};

use crate::{
    ast::{DirectiveName as D, Node, NodeKind},
    lexer::{Token, TokenKind},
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
    pub(crate) consumed_newline: Option<MarkerNewline>,
}

#[derive(Clone, Copy)]
pub(crate) enum MarkerNewline {
    Lf,
    CrLf,
    Cr,
}

impl MarkerNewline {
    #[cfg(any(test, feature = "conformance-markers"))]
    pub(crate) fn annotation(self) -> &'static str {
        match self {
            Self::Lf => "<!--oxblade-marker-lf-->",
            Self::CrLf => "<!--oxblade-marker-crlf-->",
            Self::Cr => "<!--oxblade-marker-cr-->",
        }
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        match bytes {
            b"\n" => Self::Lf,
            b"\r\n" => Self::CrLf,
            _ => Self::Cr,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TextEdit {
    pub(crate) span: Span,
    pub(crate) marker: Option<LiteralMarker>,
}

// Coordinates in the prepared source identify occurrences. Expansion appends
// each generated chunk at its own offset, even when diagnostic origins match.
#[derive(Default)]
pub(crate) struct StructuralPlan {
    sites: HashMap<Span, Placement>,
    text_edits: HashMap<Span, Vec<TextEdit>>,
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

    pub(crate) fn placement(&self, node: &Node) -> Placement {
        self.sites.get(&node.span).copied().unwrap_or_default()
    }
}

pub(super) struct Planner<'a> {
    sites: StructuralSites,
    tokens: &'a [Token],
    eligible: Vec<bool>,
    edits: Vec<TextEdit>,
    plan: StructuralPlan,
}

impl<'a> Planner<'a> {
    pub(super) fn new(source: &str, tokens: &'a [Token], sites: StructuralSites) -> Self {
        let mut edits = Vec::new();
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
            // Marker discovery may move across a literal occurrence, but
            // never move the literal bytes or a parsed operation with it.
            edits.extend(
                eligibility
                    .literal_markers
                    .into_iter()
                    .map(|marker| TextEdit {
                        span: Span::new(marker.span.file, marker.span.end, marker.span.end),
                        marker: Some(marker),
                    }),
            );
            eligibility.directives
        };
        // At the same byte, a marker comes before a following deletion.
        edits.sort_unstable_by_key(|edit| (edit.span.start, edit.marker.is_none()));
        Self {
            sites,
            tokens,
            eligible,
            edits,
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
        let placement = match opener.kind {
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

#[cfg(any(test, feature = "conformance-markers"))]
pub(crate) fn strip_markers(html: &str, open: &str, close: &str) -> String {
    html.replace(open, "")
        .replace(close, "")
        .replace(MarkerNewline::Lf.annotation(), "\n")
        .replace(MarkerNewline::CrLf.annotation(), "\r\n")
        .replace(MarkerNewline::Cr.annotation(), "\r")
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

#[cfg(test)]
#[path = "structural/native_batch.rs"]
mod batch;
