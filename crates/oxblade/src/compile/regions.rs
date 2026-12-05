use std::collections::HashMap;

use crate::{
    ast::{Expr, ExprKind, InlineKind, Literal, Node, NodeKind, RegionNode, StmtKind},
    error::{Error, ErrorKind, Result},
    eval::Evaluator,
    lexer::{DirectiveTable, Token},
    span::Span,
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
}

#[derive(Debug)]
struct Import {
    parent: Option<usize>,
    tree: String,
}

impl Regions {
    pub(crate) fn apply_imports(&self, body: &RegionProgram, eval: &mut Evaluator<'_>) {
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
                    return Err(transfer_error(node.span));
                }
                NodeKind::Code(stmts) if depth.is_some() => {
                    check_code_transfers(stmts, 0)?;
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
        self.regions
            .calls
            .insert(region.opener, self.regions.entries.len());
        self.regions.entries.push(RegionProgram {
            syntax: region.clone(),
            layout_separator: layout_separator(self.source, self.directives, tokens),
            imports: self.imports,
            rows,
        });
        self.nodes(&region.body, Some(0))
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

fn transfer_error(span: Span) -> Error {
    Error::new(
        ErrorKind::Compile,
        "break or continue crosses a region boundary",
        span,
    )
}

fn check_code_transfers(stmts: &[crate::ast::Stmt], loops: usize) -> Result<()> {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Break | StmtKind::Continue if loops == 0 => {
                return Err(transfer_error(stmt.span));
            }
            StmtKind::For { body, .. } | StmtKind::While { body, .. } => {
                check_code_transfers(&body.statements, loops + 1)?;
            }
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
        table.register_region(
            "part",
            "endpart",
            Registration {
                id: "test",
                version: "1",
            },
        );
        let mut source = String::new();
        for index in 0..64 {
            source.push_str(&format!("@use(module::item{index})\n"));
        }
        source.push_str(&"@part()@endpart\n".repeat(64));
        let program = Program::compile(FileId(0), &source, &table).unwrap();
        assert_eq!(program.regions.imports.len(), 64);
        assert_eq!(program.regions.entries.len(), 64);
        let shared = program.regions.entries[0].imports;
        assert!(shared.is_some());
        assert!(
            program
                .regions
                .entries
                .iter()
                .all(|region| region.imports == shared)
        );
    }
}
