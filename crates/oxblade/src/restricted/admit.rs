//! Exhaustive AST admission and private `CheckedProgram` minting.

use std::sync::Arc;

use crate::{
    ast::{
        BinaryOp, BlockKind, Branch, Condition, ConditionKind, EchoKind, Expr, ExprKind,
        InlineKind, Literal, LoopKind, Node, NodeKind, Pattern, PatternKind, UnaryOp,
    },
    compile::Program,
    span::{FileId, Span},
};

use super::{
    budget::CompileMeter,
    compile::INLINE_FILE_ID,
    diag::{INLINE_SOURCE_NAME, LineIndex, RestrictedFailure},
};

/// Sealed policy revision for [`super::RestrictedPolicy::v1`].
pub(crate) const POLICY_V1_REVISION: u32 = 1;

/// Sealed compile-configuration fingerprint for restricted v1.
pub(crate) const RESTRICTED_COMPILE_CONFIG_V1: u64 = 0x5245_5354_5249_4354;

/// An immutable, admitted restricted program.
///
/// All fields are strictly private to this module so only [`admit_program`] can mint a
/// `CheckedProgram`. The restricted executor accepts only `&CheckedProgram`, enforcing
/// the admission seal at compile time across the entire crate.
#[derive(Debug)]
pub(crate) struct CheckedProgram {
    env_id: u64,
    policy_revision: u32,
    compile_config: u64,
    name: &'static str,
    file_id: FileId,
    source_hash: [u8; 32],
    source: Arc<str>,
    lines: Arc<LineIndex>,
    program: Arc<Program>,
    retained_bytes: usize,
}

impl CheckedProgram {
    #[inline]
    pub(crate) fn source(&self) -> &str {
        self.source.as_ref()
    }

    #[inline]
    pub(crate) fn lines(&self) -> &Arc<LineIndex> {
        &self.lines
    }

    #[inline]
    pub(crate) fn program(&self) -> &Program {
        self.program.as_ref()
    }

    #[inline]
    pub(crate) fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }

    #[cfg(test)]
    pub(crate) fn env_id(&self) -> u64 {
        self.env_id
    }

    #[cfg(test)]
    pub(crate) fn source_hash(&self) -> [u8; 32] {
        self.source_hash
    }

    /// Test-only helper to clone an already-admitted handle with one altered cache identity
    /// field in order to verify strict cache-key mismatch rejection.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn clone_with_identity_for_test(
        &self,
        env_id: u64,
        policy_revision: u32,
        compile_config: u64,
        name: &'static str,
        file_id: FileId,
        source_hash: [u8; 32],
        source: &str,
    ) -> Arc<Self> {
        Arc::new(Self {
            env_id,
            policy_revision,
            compile_config,
            name,
            file_id,
            source_hash,
            source: Arc::from(source),
            lines: Arc::clone(&self.lines),
            program: Arc::clone(&self.program),
            retained_bytes: self.retained_bytes,
        })
    }

    /// Checks full cache identity, including exact prepared source byte equality.
    /// The caller must charge worst-case byte comparison work to phase P before calling.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn matches(
        &self,
        env_id: u64,
        policy_revision: u32,
        compile_config: u64,
        name: &str,
        file_id: FileId,
        source_hash: &[u8; 32],
        source: &str,
    ) -> bool {
        self.env_id == env_id
            && self.policy_revision == policy_revision
            && self.compile_config == compile_config
            && self.name == name
            && self.file_id == file_id
            && self.source_hash == *source_hash
            && self.source.as_ref() == source
    }
}

/// Computes a fast 256-bit digest over `bytes` to accelerate cache comparisons.
///
/// Never used as a substitute for exact byte equality.
pub(crate) fn source_digest(bytes: &[u8]) -> [u8; 32] {
    // Four independent FNV-1a / SplitMix64 lanes (dependency-free, deterministic, fast).
    let mut s = [
        0xcbf2_9ce4_8422_2325u64 ^ (bytes.len() as u64),
        0x8422_2325_cbf2_9ce4u64 ^ (bytes.len() as u64).rotate_left(17),
        0x9e37_79b9_7f4a_7c15u64 ^ (bytes.len() as u64).rotate_left(33),
        0xd6e8_feb8_6659_fd93u64 ^ (bytes.len() as u64).rotate_left(49),
    ];
    for (i, &b) in bytes.iter().enumerate() {
        let lane = i & 3;
        s[lane] ^= u64::from(b);
        s[lane] = s[lane].wrapping_mul(0x0000_0100_0000_01b3);
        if lane == 3 {
            s[0] = s[0].wrapping_add(s[1].rotate_left(13));
            s[2] = s[2].wrapping_add(s[3].rotate_left(29));
        }
    }
    let mut out = [0u8; 32];
    for (idx, word) in s.iter().enumerate() {
        let mut z = word.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        out[idx * 8..(idx + 1) * 8].copy_from_slice(&z.to_le_bytes());
    }
    out
}

/// Exhaustively validates `program` against restricted policy v1 and mints a [`CheckedProgram`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_program(
    env_id: u64,
    policy_revision: u32,
    compile_config: u64,
    source_hash: [u8; 32],
    source: &str,
    lines: Arc<LineIndex>,
    program: Arc<Program>,
    meter: &mut CompileMeter,
) -> Result<CheckedProgram, RestrictedFailure> {
    if program.has_executable_side_tables() {
        return Err(meter.record_failure(RestrictedFailure::check(
            "restricted.side-table",
            program.template.span,
        )));
    }

    let mut admitter = Admitter {
        meter,
        retained_bytes: size_of::<CheckedProgram>()
            .saturating_add(size_of::<Program>())
            .saturating_add(size_of::<LineIndex>())
            .saturating_add(INLINE_SOURCE_NAME.len())
            .saturating_add(source.len())
            .saturating_add(lines.retained_bytes()),
    };
    admitter.admit_nodes(&program.template.nodes)?;
    let retained_bytes = admitter.retained_bytes;

    // Charge the owned source Arc<str> copy and its prepaid teardown before allocating.
    meter.charge_owned(source.len(), source.len().max(1), Some(0))?;
    let source_arc: Arc<str> = Arc::from(source);

    Ok(CheckedProgram {
        env_id,
        policy_revision,
        compile_config,
        name: INLINE_SOURCE_NAME,
        file_id: INLINE_FILE_ID,
        source_hash,
        source: source_arc,
        lines,
        program,
        retained_bytes,
    })
}

struct Admitter<'m> {
    meter: &'m mut CompileMeter,
    retained_bytes: usize,
}

impl Admitter<'_> {
    fn account_bytes(&mut self, bytes: usize) {
        self.retained_bytes = self.retained_bytes.saturating_add(bytes);
    }

    fn admit_nodes(&mut self, nodes: &[Node]) -> Result<(), RestrictedFailure> {
        self.account_bytes(nodes.len().saturating_mul(size_of::<Node>()));
        for node in nodes {
            self.admit_node(node)?;
        }
        Ok(())
    }

    fn admit_node(&mut self, node: &Node) -> Result<(), RestrictedFailure> {
        self.meter.enter_admission_depth(node.span.start)?;
        let result = self.admit_node_inner(node);
        self.meter.leave_admission_depth();
        result
    }

    fn admit_node_inner(&mut self, node: &Node) -> Result<(), RestrictedFailure> {
        self.meter.charge_work(1, Some(node.span.start))?;
        match &node.kind {
            NodeKind::Text(text) => {
                self.account_bytes(text.len());
                Ok(())
            }
            NodeKind::Comment => Ok(()),
            NodeKind::Echo(kind, expr) => match kind {
                EchoKind::Escaped | EchoKind::Legacy => self.admit_expr(expr),
                EchoKind::Raw => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.raw-echo", node.span))),
            },
            NodeKind::Inline {
                kind,
                args,
                raw_args: _,
            } => self.admit_inline(node.span, kind, args),
            NodeKind::Conditional(branches) => self.admit_conditional(node.span, branches),
            NodeKind::Loop {
                kind,
                pattern,
                iterable,
                body,
                empty,
            } => self.admit_loop(node.span, kind, pattern, iterable, body, empty.as_deref()),
            NodeKind::While { .. } => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.node-while", node.span))),
            NodeKind::Switch { .. } => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.node-switch",
                node.span,
            ))),
            NodeKind::Code(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.node-code", node.span))),
            NodeKind::Block { kind, .. } => {
                let code = match kind {
                    BlockKind::Once => "restricted.block-once",
                    BlockKind::Push => "restricted.block-push",
                    BlockKind::PushOnce => "restricted.block-push-once",
                    BlockKind::Prepend => "restricted.block-prepend",
                    BlockKind::PrependOnce => "restricted.block-prepend-once",
                    BlockKind::Fragment => "restricted.block-fragment",
                    BlockKind::Component => "restricted.block-component",
                    BlockKind::ComponentFirst => "restricted.block-component-first",
                    BlockKind::Slot => "restricted.block-slot",
                    BlockKind::Lang => "restricted.block-lang",
                    BlockKind::Custom(_) => "restricted.block-custom",
                };
                Err(self
                    .meter
                    .record_failure(RestrictedFailure::check(code, node.span)))
            }
            NodeKind::Region(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.node-region",
                node.span,
            ))),
            NodeKind::Section { .. } => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.node-section",
                node.span,
            ))),
            NodeKind::PushIf(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.node-push-if",
                node.span,
            ))),
            NodeKind::Props(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.node-props", node.span))),
            NodeKind::Aware(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.node-aware", node.span))),
            NodeKind::Inject(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.node-inject",
                node.span,
            ))),
            NodeKind::Use(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.node-use", node.span))),
            NodeKind::Component(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.node-component",
                node.span,
            ))),
            NodeKind::Slot(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.node-slot", node.span))),
        }
    }

    fn admit_inline(
        &mut self,
        span: Span,
        kind: &InlineKind,
        args: &[Expr],
    ) -> Result<(), RestrictedFailure> {
        match kind {
            InlineKind::Checked
            | InlineKind::Selected
            | InlineKind::Disabled
            | InlineKind::Readonly
            | InlineKind::Required
            | InlineKind::Bool => {
                if args.len() != 1 {
                    return Err(self.meter.record_failure(RestrictedFailure::check(
                        "restricted.inline-arity",
                        span,
                    )));
                }
                self.account_bytes(size_of::<Expr>());
                self.admit_expr(&args[0])
            }
            InlineKind::Extends => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-extends", span))),
            InlineKind::ExtendsFirst => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.inline-extends-first",
                span,
            ))),
            InlineKind::Yield => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-yield", span))),
            InlineKind::Parent => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-parent", span))),
            InlineKind::Include => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-include", span))),
            InlineKind::IncludeIf => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.inline-include-if",
                span,
            ))),
            InlineKind::IncludeWhen => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.inline-include-when",
                span,
            ))),
            InlineKind::IncludeUnless => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.inline-include-unless",
                span,
            ))),
            InlineKind::IncludeFirst => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.inline-include-first",
                span,
            ))),
            InlineKind::IncludeIsolated => Err(self.meter.record_failure(
                RestrictedFailure::check("restricted.inline-include-isolated", span),
            )),
            InlineKind::Each => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-each", span))),
            InlineKind::Stack => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-stack", span))),
            InlineKind::Class => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-class", span))),
            InlineKind::Style => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-style", span))),
            InlineKind::Csrf => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-csrf", span))),
            InlineKind::Method => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-method", span))),
            InlineKind::Json => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-json", span))),
            InlineKind::Js => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-js", span))),
            InlineKind::Lang => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-lang", span))),
            InlineKind::Choice => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-choice", span))),
            InlineKind::Vite => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-vite", span))),
            InlineKind::ViteReactRefresh => Err(self.meter.record_failure(
                RestrictedFailure::check("restricted.inline-vite-react-refresh", span),
            )),
            InlineKind::Fonts => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-fonts", span))),
            InlineKind::Dump => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-dump", span))),
            InlineKind::Dd => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-dd", span))),
            InlineKind::Unset => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-unset", span))),
            InlineKind::Break => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-break", span))),
            InlineKind::Continue => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-continue", span))),
            InlineKind::Slot => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-slot", span))),
            InlineKind::Custom(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.inline-custom", span))),
        }
    }

    fn admit_conditional(
        &mut self,
        node_span: Span,
        branches: &[Branch],
    ) -> Result<(), RestrictedFailure> {
        if branches.is_empty() {
            return Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.conditional-empty",
                node_span,
            )));
        }
        self.account_bytes(branches.len().saturating_mul(size_of::<Branch>()));
        for (idx, branch) in branches.iter().enumerate() {
            self.meter.charge_work(1, Some(branch.span.start))?;
            match &branch.test {
                Some(cond) => {
                    self.admit_condition(branch.span, idx == 0, cond)?;
                }
                None => {
                    if idx == 0 || idx + 1 != branches.len() {
                        return Err(self.meter.record_failure(RestrictedFailure::check(
                            "restricted.conditional-order",
                            branch.span,
                        )));
                    }
                }
            }
            self.admit_nodes(&branch.body)?;
        }
        Ok(())
    }

    fn admit_condition(
        &mut self,
        span: Span,
        is_first: bool,
        cond: &Condition,
    ) -> Result<(), RestrictedFailure> {
        match &cond.kind {
            ConditionKind::If => {
                if cond.args.len() != 1 {
                    return Err(self.meter.record_failure(RestrictedFailure::check(
                        "restricted.condition-arity",
                        span,
                    )));
                }
                self.account_bytes(size_of::<Expr>());
                self.admit_expr(&cond.args[0])
            }
            ConditionKind::Unless => {
                if !is_first {
                    return Err(self.meter.record_failure(RestrictedFailure::check(
                        "restricted.conditional-order",
                        span,
                    )));
                }
                if cond.args.len() != 1 {
                    return Err(self.meter.record_failure(RestrictedFailure::check(
                        "restricted.condition-arity",
                        span,
                    )));
                }
                self.account_bytes(size_of::<Expr>());
                self.admit_expr(&cond.args[0])
            }
            ConditionKind::Isset => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.condition-isset", span))),
            ConditionKind::Empty => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.condition-empty", span))),
            ConditionKind::Auth => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.condition-auth", span))),
            ConditionKind::Guest => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.condition-guest", span))),
            ConditionKind::Can => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.condition-can", span))),
            ConditionKind::Cannot => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.condition-cannot",
                span,
            ))),
            ConditionKind::CanAny => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.condition-canany",
                span,
            ))),
            ConditionKind::Env => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.condition-env", span))),
            ConditionKind::Production => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.condition-production",
                span,
            ))),
            ConditionKind::Session => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.condition-session",
                span,
            ))),
            ConditionKind::Context => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.condition-context",
                span,
            ))),
            ConditionKind::HasSection => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.condition-has-section",
                span,
            ))),
            ConditionKind::SectionMissing => Err(self.meter.record_failure(
                RestrictedFailure::check("restricted.condition-section-missing", span),
            )),
            ConditionKind::HasStack => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.condition-has-stack",
                span,
            ))),
            ConditionKind::Error => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.condition-error", span))),
            ConditionKind::Custom { .. } => Err(self.meter.record_failure(
                RestrictedFailure::check("restricted.condition-custom", span),
            )),
        }
    }

    fn admit_loop(
        &mut self,
        node_span: Span,
        kind: &LoopKind,
        pattern: &Pattern,
        iterable: &Expr,
        body: &[Node],
        empty: Option<&[Node]>,
    ) -> Result<(), RestrictedFailure> {
        match kind {
            LoopKind::For => {
                return Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.loop-for", node_span)));
            }
            LoopKind::Foreach => {
                if empty.is_some() {
                    return Err(self.meter.record_failure(RestrictedFailure::check(
                        "restricted.loop-shape",
                        node_span,
                    )));
                }
            }
            LoopKind::Forelse => {
                if empty.is_none() {
                    return Err(self.meter.record_failure(RestrictedFailure::check(
                        "restricted.loop-shape",
                        node_span,
                    )));
                }
            }
        }
        self.admit_pattern(pattern)?;
        self.admit_expr(iterable)?;
        self.admit_nodes(body)?;
        if let Some(empty_body) = empty {
            self.admit_nodes(empty_body)?;
        }
        Ok(())
    }

    fn admit_pattern(&mut self, pattern: &Pattern) -> Result<(), RestrictedFailure> {
        self.meter.charge_work(1, Some(pattern.span.start))?;
        match &pattern.kind {
            PatternKind::Binding(name) => {
                self.account_bytes(size_of::<Pattern>().saturating_add(name.len()));
                Ok(())
            }
            PatternKind::Wildcard => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.pattern-wildcard",
                pattern.span,
            ))),
            PatternKind::Literal(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.pattern-literal",
                pattern.span,
            ))),
            PatternKind::Path(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.pattern-path",
                pattern.span,
            ))),
            PatternKind::Tuple(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.pattern-tuple",
                pattern.span,
            ))),
            PatternKind::List(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.pattern-list",
                pattern.span,
            ))),
            PatternKind::Or(_) => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.pattern-or",
                pattern.span,
            ))),
        }
    }

    fn admit_expr(&mut self, expr: &Expr) -> Result<(), RestrictedFailure> {
        self.meter.enter_admission_depth(expr.span.start)?;
        let result = self.admit_expr_inner(expr);
        self.meter.leave_admission_depth();
        result
    }

    fn admit_expr_inner(&mut self, expr: &Expr) -> Result<(), RestrictedFailure> {
        self.meter.charge_work(1, Some(expr.span.start))?;
        match &expr.kind {
            ExprKind::Literal(lit) => match lit {
                Literal::Null | Literal::Bool(_) | Literal::Int(_) => Ok(()),
                Literal::Float(value) => {
                    if value.is_finite() {
                        Ok(())
                    } else {
                        Err(self.meter.record_failure(RestrictedFailure::check(
                            "restricted.non-finite-float",
                            expr.span,
                        )))
                    }
                }
                Literal::String(text) => {
                    self.account_bytes(text.len());
                    Ok(())
                }
            },
            ExprKind::Path(segments) => {
                if segments.len() != 1 {
                    return Err(self.meter.record_failure(RestrictedFailure::check(
                        "restricted.qualified-path",
                        expr.span,
                    )));
                }
                self.account_bytes(size_of::<String>().saturating_add(segments[0].len()));
                Ok(())
            }
            ExprKind::Field {
                receiver,
                name,
                optional: _,
            } => {
                self.account_bytes(size_of::<Expr>().saturating_add(name.len()));
                self.admit_expr(receiver)
            }
            ExprKind::Index {
                receiver,
                index,
                optional: _,
            } => {
                self.account_bytes(size_of::<Expr>().saturating_mul(2));
                self.admit_expr(receiver)?;
                self.admit_expr(index)
            }
            ExprKind::Unary { op, value } => match op {
                UnaryOp::Not => {
                    self.account_bytes(size_of::<Expr>());
                    self.admit_expr(value)
                }
                UnaryOp::Negate => Err(self.meter.record_failure(RestrictedFailure::check(
                    "restricted.unary-negate",
                    expr.span,
                ))),
            },
            ExprKind::Binary { op, left, right } => match op {
                BinaryOp::Coalesce | BinaryOp::And | BinaryOp::Or | BinaryOp::Eq | BinaryOp::Ne => {
                    self.account_bytes(size_of::<Expr>().saturating_mul(2));
                    self.admit_expr(left)?;
                    self.admit_expr(right)
                }
                BinaryOp::Lt => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-lt", expr.span))),
                BinaryOp::Le => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-le", expr.span))),
                BinaryOp::Gt => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-gt", expr.span))),
                BinaryOp::Ge => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-ge", expr.span))),
                BinaryOp::Xor => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-xor", expr.span))),
                BinaryOp::Add => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-add", expr.span))),
                BinaryOp::Sub => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-sub", expr.span))),
                BinaryOp::Mul => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-mul", expr.span))),
                BinaryOp::Div => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-div", expr.span))),
                BinaryOp::Rem => Err(self
                    .meter
                    .record_failure(RestrictedFailure::check("restricted.binary-rem", expr.span))),
            },
            ExprKind::List(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-list", expr.span))),
            ExprKind::Tuple(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-tuple", expr.span))),
            ExprKind::Map(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-map", expr.span))),
            ExprKind::ConditionalEntry { .. } => Err(self.meter.record_failure(
                RestrictedFailure::check("restricted.expr-conditional-entry", expr.span),
            )),
            ExprKind::NamedArgument { .. } => Err(self.meter.record_failure(
                RestrictedFailure::check("restricted.expr-named-argument", expr.span),
            )),
            ExprKind::Call { .. } => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-call", expr.span))),
            ExprKind::Method { .. } => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.expr-method",
                expr.span,
            ))),
            ExprKind::Try(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-try", expr.span))),
            ExprKind::Cast { .. } => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-cast", expr.span))),
            ExprKind::Range { .. } => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-range", expr.span))),
            ExprKind::If { .. } => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-if", expr.span))),
            ExprKind::Block(_) => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-block", expr.span))),
            ExprKind::Match { .. } => Err(self
                .meter
                .record_failure(RestrictedFailure::check("restricted.expr-match", expr.span))),
            ExprKind::Closure { .. } => Err(self.meter.record_failure(RestrictedFailure::check(
                "restricted.expr-closure",
                expr.span,
            ))),
        }
    }
}
