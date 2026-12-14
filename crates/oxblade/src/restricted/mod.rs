//! Restricted policy for untrusted Blade templates.
//!
//! See `design/decisions/restricted-policy.md` for the v1 language, data preflight,
//! phase-separated resource budgets, single-slot cache, and diagnostic contract.

pub(crate) mod admit;
pub(crate) mod budget;
pub(crate) mod compile;
pub(crate) mod diag;
pub(crate) mod eval;
pub(crate) mod preflight;
#[cfg(test)]
mod tests;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use serde_json::{Map, Value};

use crate::error::Result;

use self::{
    admit::{
        CheckedProgram, POLICY_V1_REVISION, RESTRICTED_COMPILE_CONFIG_V1, admit_program,
        source_digest,
    },
    budget::{CompileMeter, EvalMeter, PhaseMeter, RestrictedLimits},
    compile::{INLINE_FILE_ID, compile_restricted},
    diag::{INLINE_SOURCE_NAME, LineIndex, RestrictedFailure, format_diagnostic},
    eval::eval_restricted,
    preflight::preflight_json,
};

static NEXT_ENV_ID: AtomicU64 = AtomicU64::new(1);

type RestrictedOutcome<'a, T> =
    std::result::Result<T, (RestrictedFailure, Option<&'a str>, Option<Arc<LineIndex>>)>;

/// A built-in policy for untrusted Blade source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestrictedPolicy {
    revision: u32,
    limits: RestrictedLimits,
}

impl RestrictedPolicy {
    /// Selects the fixed v1 language, data rules, and resource ceilings.
    pub fn v1() -> Self {
        Self {
            revision: POLICY_V1_REVISION,
            limits: RestrictedLimits::v1(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_limits(mut self, limits: RestrictedLimits) -> Self {
        self.limits = limits;
        self
    }
}

/// Builds a string-only restricted environment with no application registrations.
#[derive(Clone, Debug)]
pub struct RestrictedEnvironmentBuilder {
    policy: RestrictedPolicy,
}

impl RestrictedEnvironmentBuilder {
    pub(crate) fn new(policy: RestrictedPolicy) -> Self {
        Self { policy }
    }

    /// Builds an environment whose policy cannot change.
    pub fn build(self) -> RestrictedEnvironment {
        let env_id = NEXT_ENV_ID.fetch_add(1, Ordering::Relaxed);
        RestrictedEnvironment {
            env_id,
            policy: self.policy,
            compile_config: RESTRICTED_COMPILE_CONFIG_V1,
            slot: Mutex::new(None),
            compile_permit: AtomicBool::new(false),
        }
    }
}

/// Evaluates untrusted Blade source over explicit JSON data.
///
/// Templates run under a fixed, small expression language with no access to
/// application code, loaders, request context, or ambient bindings.
///
/// ```
/// use oxblade::engine::{EnvironmentBuilder, RestrictedPolicy};
/// use serde_json::json;
///
/// let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
/// let data = json!({ "name": "Ada", "items": ["alpha", "beta"] });
/// let map = data.as_object().unwrap();
///
/// let template = "Hello {{ name }}: @foreach(item in items){{ item }} @endforeach";
/// env.check_str(template)?;
/// assert_eq!(env.render_str(template, map)?, "Hello Ada: alpha beta ");
///
/// // Unsafe or host-reaching directives are rejected before rendering.
/// assert!(env.check_str("@php echo 1; @endphp").is_err());
/// # Ok::<(), oxblade::error::Error>(())
/// ```
#[derive(Debug)]
pub struct RestrictedEnvironment {
    env_id: u64,
    policy: RestrictedPolicy,
    compile_config: u64,
    slot: Mutex<Option<Arc<CheckedProgram>>>,
    compile_permit: AtomicBool,
}

pub(crate) struct CompilePermitGuard<'a>(&'a AtomicBool);

impl Drop for CompilePermitGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl RestrictedEnvironment {
    /// Checks inline source without evaluating it or returning a program.
    ///
    /// On failure, returns the first bounded diagnostic with source location.
    /// A warm match reuses the cached admitted handle; a cold check does not
    /// populate the cache slot.
    pub fn check_str(&self, template: &str) -> Result<()> {
        #[cfg(test)]
        {
            self.check_str_inner(template, None)
        }
        #[cfg(not(test))]
        {
            self.check_str_inner(template)
        }
    }

    /// Renders inline source over a borrowed JSON object with no request context.
    ///
    /// Interpolation is HTML-escaped (double-encoded). The template's own literal
    /// markup is not sanitized. Checks all supplied JSON data on every call,
    /// including on a cache hit. On failure, returns one bounded diagnostic with
    /// source location and no output.
    pub fn render_str(&self, template: &str, data: &Map<String, Value>) -> Result<String> {
        #[cfg(test)]
        {
            self.render_str_inner(template, data, None, None)
        }
        #[cfg(not(test))]
        {
            self.render_str_inner(template, data)
        }
    }

    fn try_acquire_permit(&self) -> std::result::Result<CompilePermitGuard<'_>, RestrictedFailure> {
        if self
            .compile_permit
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Ok(CompilePermitGuard(&self.compile_permit))
        } else {
            Err(RestrictedFailure::limit(
                "restricted.compile-permit-busy",
                None,
                None,
            ))
        }
    }

    /// Probes the single environment-local slot under phase P.
    ///
    /// Holds the mutex only long enough to clone the `Arc`, charging worst-case
    /// comparison bytes to P before comparing prepared source bytes outside the lock.
    fn probe_slot(
        &self,
        template: &str,
        hash: &[u8; 32],
        prep: &mut PhaseMeter,
    ) -> std::result::Result<Option<Arc<CheckedProgram>>, RestrictedFailure> {
        prep.charge_work(1, None)?;
        let candidate = {
            let guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().map(Arc::clone)
        };
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        if candidate.source().len() == template.len() {
            // Charge worst-case byte comparison BEFORE checking digest or bytes.
            prep.charge_work(template.len(), None)?;
            if candidate.matches(
                self.env_id,
                self.policy.revision,
                self.compile_config,
                INLINE_SOURCE_NAME,
                INLINE_FILE_ID,
                hash,
                template,
            ) {
                return Ok(Some(candidate));
            }
        }
        // `candidate` drops here, outside the mutex; its teardown was prepaid when built.
        Ok(None)
    }

    fn publish_slot(&self, checked: &Arc<CheckedProgram>) -> bool {
        if checked.retained_bytes() > self.policy.limits.cache_max_bytes {
            return false;
        }
        let evicted = {
            let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            guard.replace(Arc::clone(checked))
        };
        // Drop any replaced handle strictly outside the mutex.
        drop(evicted);
        true
    }

    fn check_str_inner(
        &self,
        template: &str,
        #[cfg(test)] telemetry: Option<&mut budget::CallTelemetry>,
    ) -> Result<()> {
        let limits = self.policy.limits;
        let mut prep = PhaseMeter::new(
            limits.prep_work,
            limits.prep_alloc,
            "restricted.prep-work-limit",
            "restricted.prep-alloc-limit",
        );
        let mut compile = CompileMeter::new(limits);
        let mut diag = PhaseMeter::new(
            limits.diag_work,
            limits.diag_alloc,
            "restricted.diag-work-limit",
            "restricted.diag-alloc-limit",
        );

        #[cfg(test)]
        let mut t = budget::CallTelemetry::default();

        let result: RestrictedOutcome<'_, ()> = (|| {
            if template.len() > limits.max_source_bytes {
                return Err((
                    RestrictedFailure::limit("restricted.source-size-limit", None, None),
                    None,
                    None,
                ));
            }
            prep.charge_work(1usize.saturating_add(template.len()), None)
                .map_err(|f| (f, Some(template), None))?;
            let hash = source_digest(template.as_bytes());

            if self
                .probe_slot(template, &hash, &mut prep)
                .map_err(|f| (f, Some(template), None))?
                .is_some()
            {
                #[cfg(test)]
                {
                    t.cache_hit = true;
                }
                return Ok(());
            }

            let _permit = self
                .try_acquire_permit()
                .map_err(|f| (f, Some(template), None))?;
            if self
                .probe_slot(template, &hash, &mut prep)
                .map_err(|f| (f, Some(template), None))?
                .is_some()
            {
                #[cfg(test)]
                {
                    t.recheck_hit = true;
                }
                return Ok(());
            }

            #[cfg(test)]
            {
                t.compiled = true;
            }
            let (program, lines) = compile_restricted(template, &mut compile)
                .map_err(|f| (f, Some(template), None))?;
            let _checked = admit_program(
                self.env_id,
                self.policy.revision,
                self.compile_config,
                hash,
                template,
                Arc::clone(&lines),
                program,
                &mut compile,
            )
            .map_err(|f| (f, Some(template), Some(lines)))?;
            // Cold `check_str` intentionally does NOT populate the cache slot.
            Ok(())
        })();

        let out = match result {
            Ok(()) => Ok(()),
            Err((failure, admitted, lines)) => Err(format_diagnostic(
                failure,
                admitted,
                lines.as_deref(),
                &limits,
                &mut diag,
            )),
        };

        #[cfg(test)]
        if let Some(slot) = telemetry {
            t.prep_work = prep.work_used();
            t.prep_alloc = prep.alloc_cumulative();
            t.prep_peak_live = prep.peak_live_bytes();
            t.compile_work = compile.phase.work_used();
            t.compile_alloc = compile.phase.alloc_cumulative();
            t.compile_peak_live = compile.phase.peak_live_bytes();
            t.blade_tokens = compile.blade_tokens();
            t.syntax_tokens = compile.syntax_tokens();
            t.ast_nodes = compile.ast_nodes();
            t.diag_work = diag.work_used();
            t.diag_alloc = diag.alloc_cumulative();
            *slot = t;
        }

        out
    }

    fn render_str_inner(
        &self,
        template: &str,
        data: &Map<String, Value>,
        #[cfg(test)] telemetry: Option<&mut budget::CallTelemetry>,
        #[cfg(test)] before_permit: Option<&dyn Fn()>,
    ) -> Result<String> {
        let limits = self.policy.limits;
        let mut prep = PhaseMeter::new(
            limits.prep_work,
            limits.prep_alloc,
            "restricted.prep-work-limit",
            "restricted.prep-alloc-limit",
        );
        let mut compile = CompileMeter::new(limits);
        let mut eval = EvalMeter::new(limits);
        let mut diag = PhaseMeter::new(
            limits.diag_work,
            limits.diag_alloc,
            "restricted.diag-work-limit",
            "restricted.diag-alloc-limit",
        );

        #[cfg(test)]
        let mut t = budget::CallTelemetry::default();

        let result: RestrictedOutcome<'_, String> = (|| {
            if template.len() > limits.max_source_bytes {
                return Err((
                    RestrictedFailure::limit("restricted.source-size-limit", None, None),
                    None,
                    None,
                ));
            }
            prep.charge_work(1usize.saturating_add(template.len()), None)
                .map_err(|f| (f, Some(template), None))?;
            let hash = source_digest(template.as_bytes());

            let mut checked = self
                .probe_slot(template, &hash, &mut prep)
                .map_err(|f| (f, Some(template), None))?;
            #[cfg(test)]
            if checked.is_some() {
                t.cache_hit = true;
            }

            // Always preflight all supplied JSON data under P before compile or dispatch,
            // including on a warm cache hit.
            preflight_json(data, &limits, &mut prep).map_err(|f| (f, None, None))?;

            let checked = if let Some(hit) = checked.take() {
                hit
            } else {
                #[cfg(test)]
                if let Some(hook) = before_permit {
                    hook();
                }

                let permit = self
                    .try_acquire_permit()
                    .map_err(|f| (f, Some(template), None))?;
                if let Some(rechecked) = self
                    .probe_slot(template, &hash, &mut prep)
                    .map_err(|f| (f, Some(template), None))?
                {
                    drop(permit);
                    #[cfg(test)]
                    {
                        t.recheck_hit = true;
                    }
                    rechecked
                } else {
                    #[cfg(test)]
                    {
                        t.compiled = true;
                    }
                    let (program, lines) = compile_restricted(template, &mut compile)
                        .map_err(|f| (f, Some(template), None))?;
                    let admitted = admit_program(
                        self.env_id,
                        self.policy.revision,
                        self.compile_config,
                        hash,
                        template,
                        Arc::clone(&lines),
                        program,
                        &mut compile,
                    )
                    .map_err(|f| (f, Some(template), Some(lines)))?;
                    let handle = Arc::new(admitted);
                    let published = self.publish_slot(&handle);
                    #[cfg(test)]
                    {
                        t.published = published;
                    }
                    let _ = published;
                    drop(permit);
                    handle
                }
            };

            eval_restricted(&checked, data, &mut eval)
                .map_err(|f| (f, Some(template), Some(Arc::clone(checked.lines()))))
        })();

        let out = match result {
            Ok(html) => Ok(html),
            Err((failure, admitted, lines)) => Err(format_diagnostic(
                failure,
                admitted,
                lines.as_deref(),
                &limits,
                &mut diag,
            )),
        };

        #[cfg(test)]
        if let Some(slot) = telemetry {
            t.prep_work = prep.work_used();
            t.prep_alloc = prep.alloc_cumulative();
            t.prep_peak_live = prep.peak_live_bytes();
            t.compile_work = compile.phase.work_used();
            t.compile_alloc = compile.phase.alloc_cumulative();
            t.compile_peak_live = compile.phase.peak_live_bytes();
            t.blade_tokens = compile.blade_tokens();
            t.syntax_tokens = compile.syntax_tokens();
            t.ast_nodes = compile.ast_nodes();
            t.eval_work = eval.phase.work_used();
            t.eval_alloc = eval.phase.alloc_cumulative();
            t.eval_peak_live = eval.phase.peak_live_bytes();
            t.diag_work = diag.work_used();
            t.diag_alloc = diag.alloc_cumulative();
            *slot = t;
        }

        out
    }

    #[cfg(test)]
    pub(crate) fn check_str_with_telemetry(
        &self,
        template: &str,
    ) -> (Result<()>, budget::CallTelemetry) {
        let mut telemetry = budget::CallTelemetry::default();
        let res = self.check_str_inner(template, Some(&mut telemetry));
        (res, telemetry)
    }

    #[cfg(test)]
    pub(crate) fn render_str_with_telemetry(
        &self,
        template: &str,
        data: &Map<String, Value>,
    ) -> (Result<String>, budget::CallTelemetry) {
        let mut telemetry = budget::CallTelemetry::default();
        let res = self.render_str_inner(template, data, Some(&mut telemetry), None);
        (res, telemetry)
    }

    #[cfg(test)]
    pub(crate) fn render_str_with_hook(
        &self,
        template: &str,
        data: &Map<String, Value>,
        before_permit: &dyn Fn(),
    ) -> (Result<String>, budget::CallTelemetry) {
        let mut telemetry = budget::CallTelemetry::default();
        let res = self.render_str_inner(template, data, Some(&mut telemetry), Some(before_permit));
        (res, telemetry)
    }

    #[cfg(test)]
    pub(crate) fn slot_source(&self) -> Option<String> {
        let guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|entry| entry.source().to_owned())
    }

    #[cfg(test)]
    pub(crate) fn replace_slot_for_test(&self, checked: Option<Arc<CheckedProgram>>) {
        let evicted = {
            let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *guard, checked)
        };
        drop(evicted);
    }

    #[cfg(test)]
    pub(crate) fn hold_permit_for_test(&self) -> CompilePermitGuard<'_> {
        self.try_acquire_permit()
            .expect("test permit should be free")
    }
}
