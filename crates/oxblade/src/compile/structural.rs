use std::{collections::HashMap, fmt};

use crate::{
    ast::{DirectiveName as D, Node},
    lexer::{Token, TokenKind},
    parser::{StructuralSites, node_identity},
    span::Span,
};

pub(crate) fn site(name: &D, args: bool) -> bool {
    opens(name, args)
        || matches!(
            name,
            D::HasSection | D::SectionMissing | D::HasStack | D::Break | D::Continue
        )
}

fn opens(name: &D, args: bool) -> bool {
    use D::*;
    matches!(
        name,
        If | Unless | Error | Isset | Auth | Guest | Switch | Foreach | Forelse | While | For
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
    )
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Placement {
    pub(crate) open: Option<Span>,
    pub(crate) close: Option<Span>,
    pub(crate) exit: Option<Span>,
}

// Addresses identify owned node occurrences, not diagnostic spans. Program owns
// the allocations for its lifetime. Region entries share their body's Arc with
// the defining program. We never dereference an address or convert it to a pointer.
#[derive(Default)]
pub(crate) struct StructuralPlan(HashMap<usize, Placement>);

impl fmt::Debug for StructuralPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StructuralPlan")
            .field("sites", &self.0.len())
            .finish()
    }
}

impl StructuralPlan {
    pub(crate) fn placement(&self, node: &Node) -> Placement {
        self.0
            .get(&node_identity(node))
            .copied()
            .unwrap_or_default()
    }
}

pub(super) struct Planner<'a> {
    sites: StructuralSites,
    tokens: &'a [Token],
    eligible: Vec<bool>,
    plan: StructuralPlan,
}

impl<'a> Planner<'a> {
    pub(super) fn new(source: &str, tokens: &'a [Token], sites: StructuralSites) -> Self {
        let eligible = if sites.is_empty() {
            Vec::new()
        } else {
            crate::lexer::structural_eligibility(source, tokens)
        };
        Self {
            sites,
            tokens,
            eligible,
            plan: StructuralPlan::default(),
        }
    }

    pub(super) fn visit(&mut self, node: &Node) {
        let identity = node_identity(node);
        let Some(site) = self.sites.remove(&identity) else {
            return;
        };
        let opener = &self.tokens[site.opener];
        // An unsuccessful parse can discard a subtree. Never plan against a
        // recovered node that happens to reuse one of that subtree's allocations.
        if node.span.cover(opener.span) != node.span {
            return;
        }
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
            self.plan.0.insert(identity, placement);
        }
    }

    pub(super) fn finish(self) -> StructuralPlan {
        self.plan
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{
        compile::Program,
        engine::Environment,
        error::Result,
        lexer::{DirectiveTable, Mode, lex},
        loader::{Loader, Source},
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

            fn compile(
                &self,
                _: &Source,
                file: FileId,
                _: &mut dyn FnMut() -> Result<Program>,
            ) -> Result<Arc<Program>> {
                let directives = DirectiveTable::new();
                let mut tokens = lex(file, "@if(true)X @endif", &directives, Mode::Template).tokens;
                tokens[1].span.end -= 1;
                tokens[2].span.start -= 1;
                tokens[2].span.end -= 1;
                Program::compile_tokens(file, PREPARED, &directives, &tokens).map(Arc::new)
            }
        }

        assert_eq!(
            Environment::builder(Prepared)
                .build()
                .render("prepared", Default::default())?,
            "X"
        );
        Ok(())
    }
}
