//! Phase-separated work, allocation, and resource budgets for restricted execution.

use crate::error::ErrorKind;

use super::diag::RestrictedFailure;

/// Provisional v1 ceilings for [`super::RestrictedPolicy::v1`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RestrictedLimits {
    /// Maximum UTF-8 byte length of inline template source.
    pub(crate) max_source_bytes: usize,
    /// Preparation (P) work ceiling.
    pub(crate) prep_work: usize,
    /// Preparation (P) cumulative charged allocation ceiling.
    pub(crate) prep_alloc: usize,
    /// Maximum JSON container depth including the root object.
    pub(crate) json_depth: usize,
    /// Maximum total JSON values including the root object.
    pub(crate) json_values: usize,
    /// Maximum entries per JSON object or array.
    pub(crate) json_width: usize,
    /// Maximum combined UTF-8 bytes across all JSON keys and strings.
    pub(crate) json_total_text_bytes: usize,
    /// Maximum UTF-8 bytes for a single JSON key or string.
    pub(crate) json_max_text_bytes: usize,
    /// Maximum UTF-8 bytes for a text-backed JSON number representation.
    pub(crate) json_max_number_bytes: usize,

    /// Compile and admission (C) work ceiling.
    pub(crate) compile_work: usize,
    /// Compile and admission (C) cumulative charged allocation ceiling.
    pub(crate) compile_alloc: usize,
    /// Maximum Blade tokens debited during lexing (including text gaps and replaced tokens).
    pub(crate) max_blade_tokens: usize,
    /// Maximum inner syntax tokens debited across the entire template (never reset per echo).
    pub(crate) max_syntax_tokens: usize,
    /// Maximum constructed AST nodes across the entire template (including discarded nodes).
    pub(crate) max_ast_nodes: usize,
    /// Maximum template nesting depth, syntax call depth, AST height, and admission walk depth.
    pub(crate) max_depth: usize,

    /// Evaluation (E) work ceiling.
    pub(crate) eval_work: usize,
    /// Evaluation (E) cumulative charged allocation ceiling.
    pub(crate) eval_alloc: usize,
    /// Maximum rendered output bytes.
    pub(crate) eval_output: usize,
    /// Maximum total loop iterations across a render.
    pub(crate) eval_iterations: usize,
    /// Maximum cumulative traversed/expanded array items across a render.
    pub(crate) eval_expansion: usize,
    /// Maximum evaluator and loop scope depth.
    pub(crate) eval_depth: usize,

    /// Reserved diagnostic (D) work ceiling.
    pub(crate) diag_work: usize,
    /// Reserved diagnostic (D) cumulative charged allocation ceiling.
    pub(crate) diag_alloc: usize,
    /// Maximum UTF-8 bytes in the formatted diagnostic message.
    pub(crate) diag_max_bytes: usize,

    /// Maximum retained bytes for a cached admitted program in the single slot.
    pub(crate) cache_max_bytes: usize,
}

impl RestrictedLimits {
    pub(crate) const fn v1() -> Self {
        Self {
            max_source_bytes: 64 * 1024,
            prep_work: 1_000_000,
            prep_alloc: 256 * 1024,
            json_depth: 32,
            json_values: 16_384,
            json_width: 4_096,
            json_total_text_bytes: 256 * 1024,
            json_max_text_bytes: 32 * 1024,
            json_max_number_bytes: 128,

            compile_work: 8_000_000,
            compile_alloc: 16 * 1024 * 1024,
            max_blade_tokens: 8_192,
            max_syntax_tokens: 8_192,
            max_ast_nodes: 8_192,
            max_depth: 32,

            eval_work: 1_000_000,
            eval_alloc: 2 * 1024 * 1024,
            eval_output: 256 * 1024,
            eval_iterations: 10_000,
            eval_expansion: 16_384,
            eval_depth: 32,

            diag_work: 128 * 1024,
            diag_alloc: 1024,
            diag_max_bytes: 256,

            cache_max_bytes: 2 * 1024 * 1024,
        }
    }
}

/// A single phase's work and allocation meter.
///
/// Work and cumulative allocation are strictly monotonic (never refunded on error).
#[derive(Clone, Debug)]
pub(crate) struct PhaseMeter {
    work_code: &'static str,
    alloc_code: &'static str,
    work_used: usize,
    work_limit: usize,
    alloc_cumulative: usize,
    alloc_limit: usize,
    live_bytes: usize,
    peak_live_bytes: usize,
}

impl PhaseMeter {
    pub(crate) const fn new(
        work_limit: usize,
        alloc_limit: usize,
        work_code: &'static str,
        alloc_code: &'static str,
    ) -> Self {
        Self {
            work_code,
            alloc_code,
            work_used: 0,
            work_limit,
            alloc_cumulative: 0,
            alloc_limit,
            live_bytes: 0,
            peak_live_bytes: 0,
        }
    }

    #[inline]
    pub(crate) fn charge_work(
        &mut self,
        units: usize,
        offset: Option<u32>,
    ) -> Result<(), RestrictedFailure> {
        let next = self
            .work_used
            .checked_add(units)
            .filter(|&total| total <= self.work_limit)
            .ok_or_else(|| RestrictedFailure::limit(self.work_code, offset, None))?;
        self.work_used = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn charge_owned(
        &mut self,
        bytes: usize,
        teardown_work: usize,
        offset: Option<u32>,
    ) -> Result<(), RestrictedFailure> {
        // Validate both ceilings before committing either, so a failed charge is atomic.
        let next_work = self
            .work_used
            .checked_add(teardown_work)
            .filter(|&total| total <= self.work_limit)
            .ok_or_else(|| RestrictedFailure::limit(self.work_code, offset, None))?;
        let next_cum = self
            .alloc_cumulative
            .checked_add(bytes)
            .filter(|&total| total <= self.alloc_limit)
            .ok_or_else(|| RestrictedFailure::limit(self.alloc_code, offset, None))?;
        self.work_used = next_work;
        self.alloc_cumulative = next_cum;
        self.live_bytes = self.live_bytes.saturating_add(bytes);
        if self.live_bytes > self.peak_live_bytes {
            self.peak_live_bytes = self.live_bytes;
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn release_live(&mut self, bytes: usize) {
        self.live_bytes = self.live_bytes.saturating_sub(bytes);
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn work_used(&self) -> usize {
        self.work_used
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn alloc_cumulative(&self) -> usize {
        self.alloc_cumulative
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn peak_live_bytes(&self) -> usize {
        self.peak_live_bytes
    }
}

/// Phase C meter covering restricted lexing, parsing, syntax construction, and admission.
#[derive(Debug)]
pub(crate) struct CompileMeter {
    pub(crate) phase: PhaseMeter,
    pub(crate) limits: RestrictedLimits,
    blade_tokens: usize,
    syntax_tokens: usize,
    ast_nodes: usize,
    template_depth: usize,
    syntax_depth: usize,
    admission_depth: usize,
    pub(crate) failure: Option<RestrictedFailure>,
}

impl CompileMeter {
    pub(crate) fn new(limits: RestrictedLimits) -> Self {
        Self {
            phase: PhaseMeter::new(
                limits.compile_work,
                limits.compile_alloc,
                "restricted.compile-work-limit",
                "restricted.compile-alloc-limit",
            ),
            limits,
            blade_tokens: 0,
            syntax_tokens: 0,
            ast_nodes: 0,
            template_depth: 0,
            syntax_depth: 0,
            admission_depth: 0,
            failure: None,
        }
    }

    #[inline]
    pub(crate) fn failed(&self) -> bool {
        self.failure.is_some()
    }

    #[inline]
    pub(crate) fn record_failure(&mut self, failure: RestrictedFailure) -> RestrictedFailure {
        if self.failure.is_none() {
            self.failure = Some(failure);
        }
        self.failure.unwrap_or(failure)
    }

    #[inline]
    pub(crate) fn charge_work(
        &mut self,
        units: usize,
        offset: Option<u32>,
    ) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        self.phase
            .charge_work(units, offset)
            .map_err(|failure| self.record_failure(failure))
    }

    #[inline]
    pub(crate) fn charge_owned(
        &mut self,
        bytes: usize,
        teardown_work: usize,
        offset: Option<u32>,
    ) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        self.phase
            .charge_owned(bytes, teardown_work, offset)
            .map_err(|failure| self.record_failure(failure))
    }

    #[inline]
    pub(crate) fn charge_blade_token(
        &mut self,
        offset: u32,
        extra_bytes: usize,
    ) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let next = self
            .blade_tokens
            .checked_add(1)
            .filter(|&count| count <= self.limits.max_blade_tokens)
            .ok_or_else(|| {
                self.record_failure(RestrictedFailure::limit(
                    "restricted.blade-token-limit",
                    Some(offset),
                    None,
                ))
            })?;
        let alloc = size_of::<crate::lexer::Token>()
            .checked_add(extra_bytes)
            .ok_or_else(|| {
                self.record_failure(RestrictedFailure::limit(
                    "restricted.compile-alloc-limit",
                    Some(offset),
                    None,
                ))
            })?;
        self.charge_owned(alloc, 2, Some(offset))?;
        self.blade_tokens = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn charge_syntax_token(
        &mut self,
        offset: u32,
        token_bytes: usize,
    ) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let next = self
            .syntax_tokens
            .checked_add(1)
            .filter(|&count| count <= self.limits.max_syntax_tokens)
            .ok_or_else(|| {
                self.record_failure(RestrictedFailure::limit(
                    "restricted.syntax-token-limit",
                    Some(offset),
                    None,
                ))
            })?;
        self.charge_owned(token_bytes, 2, Some(offset))?;
        self.syntax_tokens = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn charge_ast_node(
        &mut self,
        offset: u32,
        bytes: usize,
    ) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let next = self
            .ast_nodes
            .checked_add(1)
            .filter(|&count| count <= self.limits.max_ast_nodes)
            .ok_or_else(|| {
                self.record_failure(RestrictedFailure::limit(
                    "restricted.ast-node-limit",
                    Some(offset),
                    None,
                ))
            })?;
        self.charge_owned(bytes, 2, Some(offset))?;
        self.ast_nodes = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn check_height(
        &mut self,
        height: usize,
        offset: u32,
    ) -> Result<usize, RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let total = self.template_depth.saturating_add(height);
        if total > self.limits.max_depth {
            return Err(self.record_failure(RestrictedFailure::limit(
                "restricted.ast-depth-limit",
                Some(offset),
                None,
            )));
        }
        Ok(height)
    }

    #[inline]
    pub(crate) fn enter_template_depth(&mut self, offset: u32) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let next = self
            .template_depth
            .checked_add(1)
            .filter(|&depth| depth <= self.limits.max_depth)
            .ok_or_else(|| {
                self.record_failure(RestrictedFailure::limit(
                    "restricted.template-depth-limit",
                    Some(offset),
                    None,
                ))
            })?;
        self.charge_work(1, Some(offset))?;
        self.template_depth = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn leave_template_depth(&mut self) {
        self.template_depth = self.template_depth.saturating_sub(1);
    }

    #[inline]
    pub(crate) fn enter_syntax_depth(&mut self, offset: u32) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let next = self
            .syntax_depth
            .checked_add(1)
            .filter(|&depth| depth <= self.limits.max_depth)
            .ok_or_else(|| {
                self.record_failure(RestrictedFailure::limit(
                    "restricted.syntax-depth-limit",
                    Some(offset),
                    None,
                ))
            })?;
        self.charge_work(1, Some(offset))?;
        self.syntax_depth = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn leave_syntax_depth(&mut self) {
        self.syntax_depth = self.syntax_depth.saturating_sub(1);
    }

    #[inline]
    pub(crate) fn enter_admission_depth(&mut self, offset: u32) -> Result<(), RestrictedFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        let next = self
            .admission_depth
            .checked_add(1)
            .filter(|&depth| depth <= self.limits.max_depth)
            .ok_or_else(|| {
                self.record_failure(RestrictedFailure::limit(
                    "restricted.admission-depth-limit",
                    Some(offset),
                    None,
                ))
            })?;
        self.charge_work(1, Some(offset))?;
        self.admission_depth = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn leave_admission_depth(&mut self) {
        self.admission_depth = self.admission_depth.saturating_sub(1);
    }

    #[inline]
    pub(crate) fn fail_syntax(
        &mut self,
        kind: ErrorKind,
        code: &'static str,
        offset: u32,
        span: Option<crate::span::Span>,
    ) -> RestrictedFailure {
        self.record_failure(RestrictedFailure::new(kind, code, Some(offset), span))
    }

    #[cfg(test)]
    pub(crate) fn blade_tokens(&self) -> usize {
        self.blade_tokens
    }

    #[cfg(test)]
    pub(crate) fn syntax_tokens(&self) -> usize {
        self.syntax_tokens
    }

    #[cfg(test)]
    pub(crate) fn ast_nodes(&self) -> usize {
        self.ast_nodes
    }
}

/// Phase E meter covering restricted evaluation, output, iterations, expansion, and scope depth.
#[derive(Debug)]
pub(crate) struct EvalMeter {
    pub(crate) phase: PhaseMeter,
    pub(crate) limits: RestrictedLimits,
    output_bytes: usize,
    iterations: usize,
    expansion: usize,
    depth: usize,
}

impl EvalMeter {
    pub(crate) fn new(limits: RestrictedLimits) -> Self {
        Self {
            phase: PhaseMeter::new(
                limits.eval_work,
                limits.eval_alloc,
                "restricted.eval-work-limit",
                "restricted.eval-alloc-limit",
            ),
            limits,
            output_bytes: 0,
            iterations: 0,
            expansion: 0,
            depth: 0,
        }
    }

    #[inline]
    pub(crate) fn charge_work(
        &mut self,
        units: usize,
        offset: u32,
    ) -> Result<(), RestrictedFailure> {
        self.phase.charge_work(units, Some(offset))
    }

    #[inline]
    pub(crate) fn charge_output(
        &mut self,
        bytes: usize,
        offset: u32,
    ) -> Result<(), RestrictedFailure> {
        let next = self
            .output_bytes
            .checked_add(bytes)
            .filter(|&total| total <= self.limits.eval_output)
            .ok_or_else(|| {
                RestrictedFailure::limit("restricted.output-limit", Some(offset), None)
            })?;
        self.output_bytes = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn charge_iteration(&mut self, offset: u32) -> Result<(), RestrictedFailure> {
        let next = self
            .iterations
            .checked_add(1)
            .filter(|&total| total <= self.limits.eval_iterations)
            .ok_or_else(|| {
                RestrictedFailure::limit("restricted.iteration-limit", Some(offset), None)
            })?;
        self.charge_work(1, offset)?;
        self.iterations = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn charge_expansion(
        &mut self,
        entries: usize,
        offset: u32,
    ) -> Result<(), RestrictedFailure> {
        let next = self
            .expansion
            .checked_add(entries)
            .filter(|&total| total <= self.limits.eval_expansion)
            .ok_or_else(|| {
                RestrictedFailure::limit("restricted.expansion-limit", Some(offset), None)
            })?;
        self.charge_work(1usize.saturating_add(entries), offset)?;
        self.expansion = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn enter_depth(&mut self, offset: u32) -> Result<(), RestrictedFailure> {
        let next = self
            .depth
            .checked_add(1)
            .filter(|&d| d <= self.limits.eval_depth)
            .ok_or_else(|| {
                RestrictedFailure::limit("restricted.eval-depth-limit", Some(offset), None)
            })?;
        self.charge_work(1, offset)?;
        self.depth = next;
        Ok(())
    }

    #[inline]
    pub(crate) fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

/// Phase telemetry captured for internal calibration and boundary tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CallTelemetry {
    pub(crate) prep_work: usize,
    pub(crate) prep_alloc: usize,
    pub(crate) prep_peak_live: usize,
    pub(crate) compile_work: usize,
    pub(crate) compile_alloc: usize,
    pub(crate) compile_peak_live: usize,
    pub(crate) blade_tokens: usize,
    pub(crate) syntax_tokens: usize,
    pub(crate) ast_nodes: usize,
    pub(crate) eval_work: usize,
    pub(crate) eval_alloc: usize,
    pub(crate) eval_peak_live: usize,
    pub(crate) diag_work: usize,
    pub(crate) diag_alloc: usize,
    pub(crate) cache_hit: bool,
    pub(crate) recheck_hit: bool,
    pub(crate) compiled: bool,
    pub(crate) published: bool,
}
