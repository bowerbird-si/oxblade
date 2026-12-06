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
}

// Coordinates in the prepared source identify occurrences. Expansion appends
// each generated chunk at its own offset, even when diagnostic origins match.
#[derive(Default)]
pub(crate) struct StructuralPlan {
    sites: HashMap<Span, Placement>,
    literal_markers: HashMap<Span, Vec<LiteralMarker>>,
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
        self.sites.is_empty() && self.literal_markers.is_empty()
    }

    pub(crate) fn literal_markers(&self, node: &Node) -> &[LiteralMarker] {
        self.literal_markers
            .get(&node.span)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn placement(&self, node: &Node) -> Placement {
        self.sites.get(&node.span).copied().unwrap_or_default()
    }
}

pub(super) struct Planner<'a> {
    sites: StructuralSites,
    tokens: &'a [Token],
    eligible: Vec<bool>,
    literal_markers: Vec<LiteralMarker>,
    plan: StructuralPlan,
}

impl<'a> Planner<'a> {
    pub(super) fn new(source: &str, tokens: &'a [Token], sites: StructuralSites) -> Self {
        let (eligible, literal_markers) = if sites.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let eligibility = crate::lexer::structural_eligibility(source, tokens);
            (eligibility.directives, eligibility.literal_markers)
        };
        let mut literal_markers = literal_markers;
        literal_markers.sort_unstable_by_key(|marker| marker.span.start);
        Self {
            sites,
            tokens,
            eligible,
            literal_markers,
            plan: StructuralPlan::default(),
        }
    }

    pub(super) fn visit(&mut self, node: &Node) {
        let identity = node.span;
        if let NodeKind::Text(text) = &node.kind {
            // Escapes, raw blocks and synthetic separators cannot own literal
            // matches. Those matches were discovered only in lexer text.
            let first = self
                .literal_markers
                .partition_point(|marker| marker.span.start < identity.start);
            let last = self
                .literal_markers
                .partition_point(|marker| marker.span.start < identity.end);
            if first < last && text.len() <= (identity.end - identity.start) as usize {
                self.plan
                    .literal_markers
                    .insert(identity, self.literal_markers[first..last].to_vec());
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
