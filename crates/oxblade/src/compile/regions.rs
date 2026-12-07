use std::{collections::HashMap, sync::Arc};

use crate::{
    ast::{
        BlockKind, ConditionKind, DirectiveName, Expr, ExprKind, InlineKind, Literal, Node,
        NodeKind, RegionNode,
    },
    closures::ClosureProgram,
    error::{Error, ErrorKind, Result},
    eval::Eval,
    lexer::{DirectiveTable, Token, TokenKind},
    span::Span,
    syntax,
};

use super::{RowProgram, layout_separator, slots};

#[derive(Debug, Default)]
pub(crate) struct Regions {
    entries: Vec<RegionProgram>,
    calls: HashMap<Span, usize>,
    imports: Vec<Import>,
}

#[derive(Debug)]
pub(crate) struct RegionProgram {
    pub(crate) syntax: RegionNode,
    pub(crate) layout_separator: bool,
    imports: Option<usize>,
    pub(crate) rows: HashMap<Span, RowProgram>,
    /// The parsed opener of a closure directive, and `None` for a region.
    pub(crate) closure: Option<Arc<ClosureProgram>>,
}

#[derive(Debug)]
struct Import {
    parent: Option<usize>,
    tree: String,
}

impl Regions {
    pub(crate) fn apply_imports(&self, body: &RegionProgram, eval: &mut Eval<'_, '_>) {
        let mut path = Vec::new();
        let mut cursor = body.imports;
        while let Some(import) = cursor.and_then(|index| self.imports.get(index)) {
            path.push(import.tree.as_str());
            cursor = import.parent;
        }
        for tree in path.into_iter().rev() {
            eval.import(tree);
        }
    }

    pub(crate) fn compile(
        nodes: &[Node],
        source: &str,
        directives: &DirectiveTable,
        tokens: &[Token],
    ) -> Result<Self> {
        let mut compiler = Compiler {
            source,
            directives,
            tokens,
            positions: tokens
                .iter()
                .enumerate()
                .map(|(i, token)| (token.span, i))
                .collect(),
            regions: Self::default(),
            imports: None,
            boundary: "region boundary",
        };
        compiler.nodes(nodes, None)?;
        Ok(compiler.regions)
    }

    pub(crate) fn entry(&self, index: usize) -> Option<&RegionProgram> {
        self.entries.get(index)
    }

    pub(crate) fn index(&self, opener: Span) -> Option<usize> {
        self.calls.get(&opener).copied()
    }
}

struct Compiler<'a> {
    source: &'a str,
    directives: &'a DirectiveTable,
    tokens: &'a [Token],
    positions: HashMap<Span, usize>,
    regions: Regions,
    imports: Option<usize>,
    /// What `@break` and `@continue` would cross in the body being compiled.
    boundary: &'static str,
}

impl Compiler<'_> {
    fn nodes(&mut self, nodes: &[Node], depth: Option<usize>) -> Result<()> {
        let imports = self.imports;
        for node in nodes {
            match &node.kind {
                NodeKind::Region(region) => self.region(region)?,
                NodeKind::Use(tree) => {
                    let index = self.regions.imports.len();
                    self.regions.imports.push(Import {
                        parent: self.imports,
                        tree: tree.clone(),
                    });
                    self.imports = Some(index);
                }
                NodeKind::Conditional(branches) => {
                    for branch in branches {
                        self.nodes(&branch.body, depth)?;
                    }
                }
                NodeKind::While { body, .. } => self.nodes(body, depth.map(|depth| depth + 1))?,
                NodeKind::Loop { body, empty, .. } => {
                    self.nodes(body, depth.map(|depth| depth + 1))?;
                    if let Some(empty) = empty {
                        self.nodes(empty, depth)?;
                    }
                }
                NodeKind::Switch { arms, .. } => {
                    for arm in arms {
                        self.nodes(&arm.body, depth.map(|depth| depth + 1))?;
                    }
                }
                NodeKind::Block { body, .. } | NodeKind::Section { body, .. } => {
                    self.nodes(body, depth)?;
                }
                NodeKind::PushIf(branches) => {
                    for branch in branches {
                        self.nodes(&branch.body, depth)?;
                    }
                }
                NodeKind::Component(component) => self.nodes(&component.body, depth)?,
                NodeKind::Slot(slot) => self.nodes(&slot.body, depth)?,
                NodeKind::Inline {
                    kind: InlineKind::Break | InlineKind::Continue,
                    args,
                    ..
                } if depth.is_some_and(|depth| exceeds_depth(args.first(), depth)) => {
                    return Err(transfer_error(node.span, self.boundary));
                }
                _ => {}
            }
        }
        self.imports = imports;
        Ok(())
    }

    fn region(&mut self, region: &RegionNode) -> Result<()> {
        let missing = || {
            Error::new(
                ErrorKind::Compile,
                "missing region token boundary",
                region.opener,
            )
        };
        let start = self.positions.get(&region.opener).ok_or_else(missing)?;
        let end = self.positions.get(&region.closer).ok_or_else(missing)?;
        let tokens = self.tokens.get(start + 1..*end).ok_or_else(missing)?;
        let mut rows = HashMap::new();
        slots::compile(&region.body, &mut rows);
        let closure = self.closure(region, *start)?;
        self.regions
            .calls
            .insert(region.opener, self.regions.entries.len());
        self.regions.entries.push(RegionProgram {
            syntax: region.clone(),
            layout_separator: layout_separator(self.source, self.directives, tokens),
            imports: self.imports,
            rows,
            closure,
        });
        let boundary = std::mem::replace(
            &mut self.boundary,
            if self
                .regions
                .entries
                .last()
                .is_some_and(|entry| entry.closure.is_some())
            {
                "closure body"
            } else {
                "region boundary"
            },
        );
        self.nodes(&region.body, Some(0))?;
        self.boundary = boundary;
        Ok(())
    }

    /// Parses the package's header and compiles the defaults of a closure directive's opener.
    ///
    /// A region has no closure program. The header's offsets count bytes in the trimmed opener
    /// text, as the package's parser saw it.
    fn closure(&self, region: &RegionNode, opener: usize) -> Result<Option<Arc<ClosureProgram>>> {
        let Some(entry) = self.directives.compile_config.closures().get(&region.kind) else {
            return Ok(None);
        };
        let invalid =
            |message: String| Error::new(ErrorKind::Compile, message, Some(region.opener));
        let TokenKind::Directive(DirectiveName::ClosureOpen(..), args) = &self.tokens[opener].kind
        else {
            return Err(invalid("missing closure opener token".to_owned()));
        };
        let Some(args) = args else {
            return Err(invalid(format!(
                "`@{}` needs its target in parentheses",
                region.kind
            )));
        };
        let text = args.slice(self.source).unwrap_or_default();
        let trimmed = text.trim();
        let base = args
            .start
            .saturating_add((text.len() - text.trim_start().len()) as u32);
        let parser = self
            .directives
            .closure_parsers()
            .get(&region.kind)
            .ok_or_else(|| invalid("missing closure parser".to_owned()))?;
        let header = parser.parse(trimmed).map_err(|error| {
            let at = base.saturating_add(error.offset as u32);
            Error::new(
                ErrorKind::Compile,
                error.message,
                Some(Span::new(region.opener.file, at, at.saturating_add(1))),
            )
        })?;
        let defaults = header
            .parameters
            .iter()
            .map(|parameter| {
                parameter
                    .default
                    .as_ref()
                    .map(|range| {
                        if range.start > range.end
                            || range.end > trimmed.len()
                            || !trimmed.is_char_boundary(range.start)
                            || !trimmed.is_char_boundary(range.end)
                        {
                            return Err(invalid(
                                "closure default range is outside the opener".to_owned(),
                            ));
                        }
                        let start = base.saturating_add(range.start as u32);
                        let end = base.saturating_add(range.end as u32);
                        syntax::parse_expression(
                            self.source,
                            Span::new(region.opener.file, start, end),
                        )
                    })
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        reject_view_state(&region.body)?;
        Ok(Some(Arc::new(ClosureProgram {
            header,
            defaults,
            style: entry.style.clone(),
        })))
    }
}

fn exceeds_depth(arg: Option<&Expr>, depth: usize) -> bool {
    match arg.map(|expr| &expr.kind) {
        Some(ExprKind::Literal(Literal::Bool(false))) => false,
        Some(ExprKind::Literal(Literal::Int(count))) => {
            !matches!(usize::try_from(*count), Ok(count) if (1..=depth).contains(&count))
        }
        _ => depth == 0,
    }
}

fn transfer_error(span: Span, boundary: &str) -> Error {
    Error::new(
        ErrorKind::Compile,
        format!("break or continue crosses a {boundary}"),
        span,
    )
}

/// Section and fragment directives have no renderer state inside a closure body.
pub(crate) fn reject_view_state(nodes: &[Node]) -> Result<()> {
    for node in nodes {
        let directive = match &node.kind {
            NodeKind::Section { .. } => Some("@section"),
            NodeKind::Block {
                kind: BlockKind::Fragment,
                ..
            } => Some("@fragment"),
            NodeKind::Inline { kind, .. } => match kind {
                InlineKind::Yield => Some("@yield"),
                InlineKind::Parent => Some("@parent"),
                InlineKind::Extends => Some("@extends"),
                InlineKind::ExtendsFirst => Some("@extendsfirst"),
                _ => None,
            },
            NodeKind::Conditional(branches) => branches.iter().find_map(|branch| {
                match branch.test.as_ref().map(|test| &test.kind)? {
                    ConditionKind::HasSection => Some("@hasSection"),
                    ConditionKind::SectionMissing => Some("@sectionMissing"),
                    _ => None,
                }
            }),
            _ => None,
        };
        if let Some(directive) = directive {
            return Err(Error::new(
                ErrorKind::Compile,
                format!(
                    "{directive} cannot appear in a closure body: the body renders with no sections or fragments"
                ),
                Some(node.span),
            ));
        }
        match &node.kind {
            NodeKind::Region(region) => reject_view_state(&region.body)?,
            NodeKind::Conditional(branches) => {
                for branch in branches {
                    reject_view_state(&branch.body)?;
                }
            }
            NodeKind::PushIf(branches) => {
                for branch in branches {
                    reject_view_state(&branch.body)?;
                }
            }
            NodeKind::Loop { body, empty, .. } => {
                reject_view_state(body)?;
                if let Some(empty) = empty {
                    reject_view_state(empty)?;
                }
            }
            NodeKind::While { body, .. }
            | NodeKind::Block { body, .. }
            | NodeKind::Section { body, .. } => reject_view_state(body)?,
            NodeKind::Switch { arms, .. } => {
                for arm in arms {
                    reject_view_state(&arm.body)?;
                }
            }
            NodeKind::Component(component) => reject_view_state(&component.body)?,
            NodeKind::Slot(slot) => reject_view_state(&slot.body)?,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compile::Program, region::Registration, span::FileId};

    #[test]
    fn sibling_regions_share_a_linear_import_arena() {
        let mut table = DirectiveTable::new();
        table.register_region("part", "endpart", Registration::new("test", "1"));
        let mut source = String::new();
        for index in 0..64 {
            source.push_str(&format!("@use(module::item{index})\n"));
        }
        source.push_str(&"@part()@endpart\n".repeat(64));
        let program = Program::compile(FileId(0), &source, &table).unwrap();
        let regions = program.regions(false).unwrap();
        assert_eq!(regions.imports.len(), 64);
        assert_eq!(regions.entries.len(), 64);
        let shared = regions.entries[0].imports;
        assert!(shared.is_some());
        assert!(
            regions
                .entries
                .iter()
                .all(|region| region.imports == shared)
        );
    }
}
