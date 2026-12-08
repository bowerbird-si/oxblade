use std::sync::{Arc, Barrier};

use serde::ser::{Serialize, SerializeStruct, Serializer};
use serde_json::{Map, Value, json};

use crate::{
    ast::*,
    compile::Program,
    engine::{EnvironmentBuilder, RestrictedPolicy},
    error::ErrorKind,
    lexer::DirectiveTable,
    span::{FileId, Span},
};

use super::{
    admit::{
        CheckedProgram, POLICY_V1_REVISION, RESTRICTED_COMPILE_CONFIG_V1, admit_program,
        source_digest,
    },
    budget::{CompileMeter, PhaseMeter, RestrictedLimits},
    compile::INLINE_FILE_ID,
    diag::{FailureKind, INLINE_SOURCE_NAME, LineIndex, resolve_cold},
    preflight::{
        JsonNumber, decode_serializable_number as decode_number_with_serialize, numbers_equal,
    },
};

fn obj(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => panic!("expected JSON object"),
    }
}

fn env_with(limits: RestrictedLimits) -> super::RestrictedEnvironment {
    EnvironmentBuilder::restricted(RestrictedPolicy::v1().with_limits(limits)).build()
}

fn span0() -> Span {
    Span::new(INLINE_FILE_ID, 0, 1)
}

fn lit_bool(b: bool) -> Expr {
    Expr {
        span: span0(),
        kind: ExprKind::Literal(Literal::Bool(b)),
    }
}

fn path_expr(name: &str) -> Expr {
    Expr {
        span: span0(),
        kind: ExprKind::Path(vec![name.to_owned()]),
    }
}

fn make_program(nodes: Vec<Node>) -> Arc<Program> {
    Arc::new(Program::from_restricted_template(Template {
        span: span0(),
        nodes,
    }))
}

fn admit_raw(program: Arc<Program>) -> Result<CheckedProgram, super::diag::RestrictedFailure> {
    let mut meter = CompileMeter::new(RestrictedLimits::v1());
    let lines = Arc::new(LineIndex::build("x", &mut meter).expect("line index"));
    admit_program(
        1,
        POLICY_V1_REVISION,
        RESTRICTED_COMPILE_CONFIG_V1,
        source_digest(b"x"),
        "x",
        lines,
        program,
        &mut meter,
    )
}

/// Custom serializer mimicking `serde_json`'s `arbitrary_precision` `$serde_json::private::Number`.
struct ArbitraryPrecisionNumber<'a>(&'a str);

impl Serialize for ArbitraryPrecisionNumber<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut s = serializer.serialize_struct("$serde_json::private::Number", 1)?;
        s.serialize_field("$serde_json::private::Number", self.0)?;
        s.end()
    }
}

/// Unexpected serializer shape (not a number or arbitrary_precision struct).
struct UnexpectedNumberShape;

impl Serialize for UnexpectedNumberShape {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str("42")
    }
}

#[test]
fn arbitrary_precision_number_boundaries_and_validation() {
    let mut prep = PhaseMeter::new(100_000, 65_536, "prep-work", "prep-alloc");
    let max_bytes = 128;

    // 128-byte finite float: "0." + 126 digits = 128 bytes.
    let exact_128 = format!("0.{}", "1".repeat(126));
    assert_eq!(exact_128.len(), 128);
    let parsed = decode_number_with_serialize(
        &ArbitraryPrecisionNumber(&exact_128),
        max_bytes,
        &mut prep,
        None,
    )
    .expect("128-byte finite decimal accepted");
    assert!(matches!(parsed, JsonNumber::Float(f) if f.is_finite()));

    // 129-byte number must fail with a limit error BEFORE scanning or parsing.
    let over_129 = format!("0.{}", "1".repeat(127));
    assert_eq!(over_129.len(), 129);
    let work_before = prep.work_used();
    let err = decode_number_with_serialize(
        &ArbitraryPrecisionNumber(&over_129),
        max_bytes,
        &mut prep,
        None,
    )
    .unwrap_err();
    assert_eq!(err.kind, FailureKind::Exceeded);
    assert_eq!(err.code, "restricted.number-length-limit");
    assert_eq!(prep.work_used(), work_before + 1);

    // Very long representation (1 MiB) fails immediately without scanning its bytes.
    let huge = "9".repeat(1024 * 1024);
    let work_before = prep.work_used();
    let err =
        decode_number_with_serialize(&ArbitraryPrecisionNumber(&huge), max_bytes, &mut prep, None)
            .unwrap_err();
    assert_eq!(err.kind, FailureKind::Exceeded);
    assert_eq!(prep.work_used(), work_before + 1);

    // i64 endpoints accepted.
    assert_eq!(
        decode_number_with_serialize(
            &ArbitraryPrecisionNumber("-9223372036854775808"),
            max_bytes,
            &mut prep,
            None,
        ),
        Ok(JsonNumber::Int(i64::MIN))
    );
    assert_eq!(
        decode_number_with_serialize(
            &ArbitraryPrecisionNumber("9223372036854775807"),
            max_bytes,
            &mut prep,
            None,
        ),
        Ok(JsonNumber::Int(i64::MAX))
    );

    // Out-of-range integers and overflow floats rejected with Render.
    for bad in [
        "9223372036854775808",
        "-9223372036854775809",
        "18446744073709551615",
        "99999999999999999999999999999999",
        "1e999",
        "-1e999",
        "01",
        "+1",
        "1.",
        ".5",
        "1e",
        "NaN",
        "inf",
        "",
        "12abc",
    ] {
        let err = decode_number_with_serialize(
            &ArbitraryPrecisionNumber(bad),
            max_bytes,
            &mut prep,
            None,
        )
        .unwrap_err();
        assert_eq!(
            err.kind,
            FailureKind::Error(ErrorKind::Render),
            "bad number `{bad}`"
        );
    }

    // Unexpected serializer shape rejected.
    let err = decode_number_with_serialize(&UnexpectedNumberShape, max_bytes, &mut prep, None)
        .unwrap_err();
    assert_eq!(err.kind, FailureKind::Error(ErrorKind::Render));
}

#[test]
fn exact_numeric_equality_edge_cases() {
    assert!(numbers_equal(JsonNumber::Int(1), JsonNumber::Float(1.0)));
    assert!(numbers_equal(JsonNumber::Float(1.0), JsonNumber::Int(1)));
    assert!(numbers_equal(JsonNumber::Int(0), JsonNumber::Float(-0.0)));
    assert!(!numbers_equal(
        JsonNumber::Int(9_007_199_254_740_993),
        JsonNumber::Float(9_007_199_254_740_992.0),
    ));
    // 2^63 as f64 is 9223372036854775808.0, strictly outside i64 range, so != i64::MAX.
    assert!(!numbers_equal(
        JsonNumber::Int(i64::MAX),
        JsonNumber::Float(9_223_372_036_854_775_808.0_f64),
    ));
    assert!(numbers_equal(
        JsonNumber::Int(i64::MIN),
        JsonNumber::Float(-9_223_372_036_854_775_808.0_f64),
    ));
    assert!(!numbers_equal(JsonNumber::Int(1), JsonNumber::Float(1.5),));
}

#[test]
fn cache_lifecycle_cold_warm_and_permit_recheck() {
    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    let data = obj(json!({"name": "Ada"}));

    // Cold check_str compiles and admits, but does NOT populate the cache slot.
    let (res, t) = env.check_str_with_telemetry("Hi {{ name }}");
    assert!(res.is_ok());
    assert!(t.compiled);
    assert!(!t.cache_hit);
    assert!(!t.published);
    assert_eq!(t.eval_work, 0);
    assert_eq!(env.slot_source(), None);

    // Cold render_str compiles, admits, publishes, and evaluates.
    let (res, t) = env.render_str_with_telemetry("Hi {{ name }}", &data);
    assert_eq!(res.unwrap(), "Hi Ada");
    assert!(t.compiled);
    assert!(t.published);
    assert!(!t.cache_hit);
    assert!(t.compile_work > 0);
    assert!(t.eval_work > 0);
    assert_eq!(env.slot_source().as_deref(), Some("Hi {{ name }}"));

    // Warm check_str hits the slot with zero compile and zero eval work.
    let (res, t) = env.check_str_with_telemetry("Hi {{ name }}");
    assert!(res.is_ok());
    assert!(t.cache_hit);
    assert!(!t.compiled);
    assert_eq!(t.compile_work, 0);
    assert_eq!(t.eval_work, 0);

    // Warm render_str hits the slot, still runs JSON preflight, zero compile work.
    let (res, t) = env.render_str_with_telemetry("Hi {{ name }}", &data);
    assert_eq!(res.unwrap(), "Hi Ada");
    assert!(t.cache_hit);
    assert!(!t.compiled);
    assert_eq!(t.compile_work, 0);
    assert!(t.prep_work > 0);
    assert!(t.eval_work > 0);

    // Failed admission leaves the good slot intact.
    let (res, t) = env.render_str_with_telemetry("{!! name !!}", &data);
    assert_eq!(res.unwrap_err().kind, ErrorKind::Check);
    assert_eq!(t.eval_work, 0);
    assert_eq!(env.slot_source().as_deref(), Some("Hi {{ name }}"));

    // Invalid JSON on a warm hit fails in P with zero compile and zero eval work, slot intact.
    let bad_data = obj(json!({"name": "Ada", "unused": u64::MAX}));
    let (res, t) = env.render_str_with_telemetry("Hi {{ name }}", &bad_data);
    assert_eq!(res.unwrap_err().kind, ErrorKind::Render);
    assert!(t.cache_hit);
    assert_eq!(t.compile_work, 0);
    assert_eq!(t.eval_work, 0);
    assert_eq!(env.slot_source().as_deref(), Some("Hi {{ name }}"));

    // Runtime error does NOT invalidate a good slot.
    let empty = obj(json!({}));
    let (res, t) = env.render_str_with_telemetry("Hi {{ name }}", &empty);
    assert_eq!(res.unwrap_err().kind, ErrorKind::Render);
    assert!(t.cache_hit);
    assert_eq!(env.slot_source().as_deref(), Some("Hi {{ name }}"));

    // Permit-recheck hit: first probe misses, preflight runs once, concurrent publication
    // installs the same source before permit acquisition, recheck hits and C stays idle!
    env.replace_slot_for_test(None);
    let source = "Recheck {{ name }}";
    let (res, t) = env.render_str_with_hook(source, &data, &|| {
        // Simulate another caller publishing `source` into the slot before we acquire the permit.
        let _ = env.render_str(source, &data).unwrap();
    });
    assert_eq!(res.unwrap(), "Recheck Ada");
    assert!(!t.cache_hit);
    assert!(t.recheck_hit);
    assert!(!t.compiled);
    assert_eq!(t.compile_work, 0);
    assert!(t.prep_work > 0);
    assert!(t.eval_work > 0);
}

#[test]
fn cache_retained_cap_and_busy_permit() {
    // Low cache cap: program runs uncached within call limits without populating the slot.
    let mut limits = RestrictedLimits::v1();
    limits.cache_max_bytes = 16;
    let env = env_with(limits);
    let data = obj(json!({"name": "Ada"}));
    let (res, t) = env.render_str_with_telemetry("Hello {{ name }}", &data);
    assert_eq!(res.unwrap(), "Hello Ada");
    assert!(t.compiled);
    assert!(!t.published);
    assert_eq!(env.slot_source(), None);

    // Busy permit: fails immediately with a limit error without waiting.
    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    let _held = env.hold_permit_for_test();
    let err = env.check_str("{{ name }}").unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.compile-permit-busy"));
    let err = env.render_str("{{ name }}", &data).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.compile-permit-busy"));
}

#[test]
fn cache_key_mismatch_fixtures_force_recompile() {
    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    let data = obj(json!({"a": "ok"}));
    let source = "{{ a }}";
    assert_eq!(env.render_str(source, &data).unwrap(), "ok");
    let baseline = {
        let guard = env.slot.lock().unwrap();
        Arc::clone(guard.as_ref().unwrap())
    };

    // Helper to clone a CheckedProgram with one mismatched identity field.
    let clone_with = |env_id, policy_revision, compile_config, name, file_id, src: &str| {
        baseline.clone_with_identity_for_test(
            env_id,
            policy_revision,
            compile_config,
            name,
            file_id,
            source_digest(src.as_bytes()),
            src,
        )
    };

    let mismatched_cases = [
        // Wrong env_id (e.g. from another environment)
        clone_with(
            baseline.env_id() + 1,
            POLICY_V1_REVISION,
            RESTRICTED_COMPILE_CONFIG_V1,
            INLINE_SOURCE_NAME,
            INLINE_FILE_ID,
            source,
        ),
        // Wrong policy revision
        clone_with(
            baseline.env_id(),
            POLICY_V1_REVISION + 1,
            RESTRICTED_COMPILE_CONFIG_V1,
            INLINE_SOURCE_NAME,
            INLINE_FILE_ID,
            source,
        ),
        // Wrong compile configuration
        clone_with(
            baseline.env_id(),
            POLICY_V1_REVISION,
            RESTRICTED_COMPILE_CONFIG_V1 ^ 1,
            INLINE_SOURCE_NAME,
            INLINE_FILE_ID,
            source,
        ),
        // Wrong source name
        clone_with(
            baseline.env_id(),
            POLICY_V1_REVISION,
            RESTRICTED_COMPILE_CONFIG_V1,
            "other.blade.html",
            INLINE_FILE_ID,
            source,
        ),
        // Wrong file ID
        clone_with(
            baseline.env_id(),
            POLICY_V1_REVISION,
            RESTRICTED_COMPILE_CONFIG_V1,
            INLINE_SOURCE_NAME,
            FileId(99),
            source,
        ),
        // Equal length, different bytes (even if hash were forced to match!)
        baseline.clone_with_identity_for_test(
            baseline.env_id(),
            POLICY_V1_REVISION,
            RESTRICTED_COMPILE_CONFIG_V1,
            INLINE_SOURCE_NAME,
            INLINE_FILE_ID,
            baseline.source_hash(),
            "{{ b }}",
        ),
    ];

    for fixture in mismatched_cases {
        env.replace_slot_for_test(Some(fixture));
        let (res, t) = env.render_str_with_telemetry(source, &data);
        assert_eq!(res.unwrap(), "ok");
        assert!(!t.cache_hit, "mismatched cache fixture must not hit");
        assert!(t.compiled);
    }
}

#[test]
fn concurrent_slot_replacement_and_live_readers() {
    let env = Arc::new(EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build());
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for tid in 0..4 {
        let env = Arc::clone(&env);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let source = format!("T{tid}:{{{{ v }}}}");
            let data = obj(json!({"v": tid}));
            barrier.wait();
            for _ in 0..50 {
                match env.render_str(&source, &data) {
                    Ok(out) => assert_eq!(out, format!("T{tid}:{tid}")),
                    Err(err) => {
                        // Permit busy under contention is allowed and bounded.
                        assert!(err.limit_kind().is_some());
                        assert!(err.message.contains("restricted.compile-permit-busy"));
                    }
                }
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn boundary_source_size_and_prep_json_limits() {
    // 1. Source size exact-at-limit and +1.
    let mut limits = RestrictedLimits::v1();
    limits.max_source_bytes = 16;
    let env = env_with(limits);
    let exact = "a".repeat(16);
    let over = "a".repeat(17);
    let empty = obj(json!({}));
    assert_eq!(env.render_str(&exact, &empty).unwrap(), exact);
    let err = env.render_str(&over, &empty).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert_eq!(err.message, "restricted.source-size-limit at <inline>:1:1");
    let err = env.check_str(&over).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert_eq!(err.message, "restricted.source-size-limit at <inline>:1:1");

    // 2. JSON depth exact-at-limit and +1 (root object = depth 1).
    let mut limits = RestrictedLimits::v1();
    limits.json_depth = 4;
    let env = env_with(limits);
    let ok_depth = obj(json!({"a": {"b": {"c": {"d": 1}}}})); // container depth 4 (root -> a -> b -> c)
    let over_depth = obj(json!({"a": {"b": {"c": {"d": {"e": 1}}}}})); // container depth 5
    // Warm empty template first, then test both cold and warm.
    assert_eq!(env.render_str("", &ok_depth).unwrap(), "");
    let (res, t) = env.render_str_with_telemetry("", &over_depth);
    assert!(res.unwrap_err().limit_kind().is_some());
    assert_eq!(t.compile_work, 0);
    assert_eq!(t.eval_work, 0);

    // 3. JSON container width exact-at-limit and +1.
    let mut limits = RestrictedLimits::v1();
    limits.json_width = 4;
    let env = env_with(limits);
    let ok_width = obj(json!({"a": 1, "b": 2, "c": 3, "d": 4}));
    let over_width = obj(json!({"a": 1, "b": 2, "c": 3, "d": 4, "e": 5}));
    assert_eq!(env.render_str("", &ok_width).unwrap(), "");
    let (res, t) = env.render_str_with_telemetry("", &over_width);
    assert!(res.unwrap_err().limit_kind().is_some());
    assert_eq!(t.eval_work, 0);

    // 4. JSON total values exact-at-limit and +1 (several arrays below width cap).
    let mut limits = RestrictedLimits::v1();
    limits.json_values = 7; // root(1) + arr1(1) + 2 items + arr2(1) + 2 items = 7
    let env = env_with(limits);
    let ok_vals = obj(json!({"a": [1, 2], "b": [3, 4]}));
    let over_vals = obj(json!({"a": [1, 2], "b": [3, 4, 5]}));
    assert_eq!(env.render_str("", &ok_vals).unwrap(), "");
    let (res, t) = env.render_str_with_telemetry("", &over_vals);
    let err = res.unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.json-value-limit"));
    assert_eq!(t.eval_work, 0);

    // 5. Per-string bytes and combined text bytes.
    let mut limits = RestrictedLimits::v1();
    limits.json_max_text_bytes = 8;
    let env = env_with(limits);
    assert_eq!(
        env.render_str("", &obj(json!({"k": "12345678"}))).unwrap(),
        ""
    );
    let err = env
        .render_str("", &obj(json!({"k": "123456789"})))
        .unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.json-string-limit"));

    let mut limits = RestrictedLimits::v1();
    limits.json_total_text_bytes = 10;
    let env = env_with(limits);
    // key "a"(1) + val "1234"(4) + key "b"(1) + val "5678"(4) = 10
    assert_eq!(
        env.render_str("", &obj(json!({"a": "1234", "b": "5678"})))
            .unwrap(),
        ""
    );
    let err = env
        .render_str("", &obj(json!({"a": "1234", "b": "56789"})))
        .unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.json-text-total-limit"));

    // 6. Prep work limit on warm exact compare (last affordable vs first over).
    let base = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    let tpl = "hello world";
    let _ = base.render_str(tpl, &empty).unwrap();
    let (_, warm_t) = base.check_str_with_telemetry(tpl);
    let exact_prep = warm_t.prep_work;

    let mut lim_ok = RestrictedLimits::v1();
    lim_ok.prep_work = exact_prep;
    let env_ok = env_with(lim_ok);
    // Prime with high enough limit by inserting a checked handle directly? Easier: use default
    // limits for cold render or test check_str_with_telemetry exact vs -1!
    let (res, _) = env_ok.check_str_with_telemetry(tpl);
    // Cold check_str charges 1 + len + probe(1) + recheck(1) = len + 3, whereas warm charges
    // 1 + len + probe(1) + compare(len) = 2*len + 2 >= len + 3.
    assert!(res.is_ok());
    let mut lim_over = RestrictedLimits::v1();
    lim_over.prep_work = tpl.len(); // strictly below 1 + len
    let env_over = env_with(lim_over);
    let err = env_over.check_str(tpl).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.prep-work-limit"));
}

#[test]
fn boundary_compile_tokens_nodes_depth_and_postfix_chains() {
    // 1. Blade token cap with comment/text gaps.
    let mut limits = RestrictedLimits::v1();
    limits.max_blade_tokens = 10;
    let env = env_with(limits);
    // 5 comments interleaved with 5 text gaps = 10 tokens (exact fit).
    let ok_src = "a{{--x--}}b{{--x--}}c{{--x--}}d{{--x--}}e{{--x--}}";
    assert!(env.check_str(ok_src).is_ok());
    let over_src = format!("{ok_src}f");
    let err = env.check_str(&over_src).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.blade-token-limit"));

    // 2. Cumulative syntax token cap across many small echoes (never reset per echo).
    let mut limits = RestrictedLimits::v1();
    limits.max_syntax_tokens = 12; // Each `{{ a }}` debits 2 syntax tokens (`a` + End) -> 6 fit, 7 fails.
    let env = env_with(limits);
    assert!(env.check_str(&"{{ a }}".repeat(6)).is_ok());
    let err = env.check_str(&"{{ a }}".repeat(7)).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.syntax-token-limit"));

    // 3. Bottom-up AST height on postfix chain `a.b.c...` with reduced cap and full cap.
    for max_depth in [6usize, 32usize] {
        let mut limits = RestrictedLimits::v1();
        limits.max_depth = max_depth;
        let env = env_with(limits);
        // `a` has expr height 1; each `.b` adds 1; Node::Echo adds 1.
        // So `a` + (max_depth - 2) `.b`s has total height = max_depth (accepted).
        let ok_chain = format!("{{{{ a{} }}}}", ".b".repeat(max_depth - 2));
        assert!(
            env.check_str(&ok_chain).is_ok(),
            "depth {max_depth} exact fit failed"
        );
        let over_chain = format!("{{{{ a{} }}}}", ".b".repeat(max_depth - 1));
        let err = env.check_str(&over_chain).unwrap_err();
        assert!(err.limit_kind().is_some());
        assert!(err.message.contains("restricted.ast-depth-limit"));

        // Same chain with a malformed tail or forbidden call still hits the limit cleanly.
        let bad_tail = format!("{{{{ a{}. }}}}", ".b".repeat(max_depth));
        let err = env.check_str(&bad_tail).unwrap_err();
        assert!(err.limit_kind().is_some());
        let call_tail = format!("{{{{ a{}() }}}}", ".b".repeat(max_depth));
        let err = env.check_str(&call_tail).unwrap_err();
        assert!(err.limit_kind().is_some());
    }

    // 4. Nested blocks + postfix chain combined height guard.
    let mut limits = RestrictedLimits::v1();
    limits.max_depth = 6;
    let env = env_with(limits);
    // 2 nested @if blocks (template_depth = 2) + Echo(1) + a.b.c(3) = 6 (exact fit).
    let ok_nested = "@if(ok)@if(ok){{ a.b.c }}@endif @endif";
    env.check_str(ok_nested).unwrap();
    let over_nested = "@if(ok)@if(ok){{ a.b.c.d }}@endif @endif";
    let err = env.check_str(over_nested).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.ast-depth-limit"));

    // 5. Grouping parentheses consume syntax depth even though they add no AST node.
    let mut limits = RestrictedLimits::v1();
    limits.max_depth = 4;
    let env = env_with(limits);
    let deep_parens = format!("{{{{ {}a{} }}}}", "(".repeat(10), ")".repeat(10));
    let err = env.check_str(&deep_parens).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.syntax-depth-limit"));

    // 6. AST node cap.
    let mut limits = RestrictedLimits::v1();
    limits.max_ast_nodes = 4;
    let env = env_with(limits);
    let err = env.check_str("{{ a }}{{ b }}{{ c }}").unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.ast-node-limit"));
}

#[test]
fn boundary_eval_work_output_iterations_expansion_and_alloc() {
    // 1. Silent loop doing long string equality hits eval work limit while iterations/output remain.
    let tpl = "@foreach(x in rows)@if(left == right)@endif\n@endforeach";
    let mut limits = RestrictedLimits::v1();
    limits.eval_work = 5_000;
    let env = env_with(limits);
    assert!(env.check_str(tpl).is_ok());

    let long = "x".repeat(2_000);
    let data = obj(json!({
        "rows": [1, 2, 3, 4, 5],
        "left": long,
        "right": long,
    }));
    let err = env.render_str(tpl, &data).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.eval-work-limit"));

    // Unequal equal-length strings also charge full length before comparing.
    let long_b = format!("{}y", "x".repeat(1_999));
    let data_neq = obj(json!({
        "rows": [1, 2, 3, 4, 5],
        "left": long,
        "right": long_b,
    }));
    let err = env.render_str(tpl, &data_neq).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.eval-work-limit"));

    // 2. Output cap exact-at-limit and +1.
    let mut limits = RestrictedLimits::v1();
    limits.eval_output = 5;
    let env = env_with(limits);
    assert_eq!(
        env.render_str("{{ s }}", &obj(json!({"s": "12345"})))
            .unwrap(),
        "12345"
    );
    let err = env
        .render_str("{{ s }}", &obj(json!({"s": "123456"})))
        .unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.output-limit"));

    // Escaped output hitting cap mid-escape fails cleanly with no output.
    let err = env
        .render_str("{{ s }}", &obj(json!({"s": "<>"}))) // "&lt;&gt;" = 8 > 5
        .unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.output-limit"));

    // 3. Iterations cap exact-at-limit and +1.
    let mut limits = RestrictedLimits::v1();
    limits.eval_iterations = 3;
    let env = env_with(limits);
    let loop_tpl = "@foreach(x in rows){{ x }}@endforeach";
    assert_eq!(
        env.render_str(loop_tpl, &obj(json!({"rows": [1, 2, 3]})))
            .unwrap(),
        "123"
    );
    let err = env
        .render_str(loop_tpl, &obj(json!({"rows": [1, 2, 3, 4]})))
        .unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.iteration-limit"));

    // 4. Expansion cap exact-at-limit and +1.
    let mut limits = RestrictedLimits::v1();
    limits.eval_expansion = 3;
    let env = env_with(limits);
    assert_eq!(
        env.render_str(loop_tpl, &obj(json!({"rows": [1, 2, 3]})))
            .unwrap(),
        "123"
    );
    let err = env
        .render_str(loop_tpl, &obj(json!({"rows": [1, 2, 3, 4]})))
        .unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.expansion-limit"));

    // 5. Eval alloc cap.
    let mut limits = RestrictedLimits::v1();
    limits.eval_alloc = 2_000;
    let env = env_with(limits);
    let err = env
        .render_str("{{ s }}", &obj(json!({"s": "a".repeat(3_000)})))
        .unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.contains("restricted.eval-alloc-limit"));
}

#[test]
fn admission_rejects_side_tables_and_all_denied_variants_directly() {
    // 1. Program compiled by ordinary compiler carries side tables (e.g. read_only / row_programs)
    //    and MUST be rejected by admit_program.
    let ordinary = Arc::new(
        Program::compile(INLINE_FILE_ID, "{{ name }}", &DirectiveTable::default()).unwrap(),
    );
    assert!(ordinary.has_executable_side_tables());
    let err = admit_raw(ordinary).unwrap_err();
    assert_eq!(err.kind, FailureKind::Error(ErrorKind::Check));
    assert_eq!(err.code, "restricted.side-table");

    // 2. Simulated template directive expansion producing a raw echo at the authored call site.
    let authored_span = Span::new(INLINE_FILE_ID, 4, 15);
    let expanded = make_program(vec![Node {
        span: authored_span,
        kind: NodeKind::Echo(EchoKind::Raw, path_expr("name")),
    }]);
    let err = admit_raw(expanded).unwrap_err();
    assert_eq!(err.kind, FailureKind::Error(ErrorKind::Check));
    assert_eq!(err.code, "restricted.raw-echo");
    assert_eq!(err.span, Some(authored_span));

    // 3. Impossible / malformed AST shapes injected directly at admission boundary.
    let malformed_nodes: Vec<(&str, NodeKind)> = vec![
        ("empty conditional", NodeKind::Conditional(vec![])),
        (
            "else first",
            NodeKind::Conditional(vec![Branch {
                test: None,
                body: vec![],
                span: span0(),
            }]),
        ),
        (
            "else not last",
            NodeKind::Conditional(vec![
                Branch {
                    test: Some(Condition {
                        kind: ConditionKind::If,
                        args: vec![lit_bool(true)],
                    }),
                    body: vec![],
                    span: span0(),
                },
                Branch {
                    test: None,
                    body: vec![],
                    span: span0(),
                },
                Branch {
                    test: Some(Condition {
                        kind: ConditionKind::If,
                        args: vec![lit_bool(false)],
                    }),
                    body: vec![],
                    span: span0(),
                },
            ]),
        ),
        (
            "unless as second branch",
            NodeKind::Conditional(vec![
                Branch {
                    test: Some(Condition {
                        kind: ConditionKind::If,
                        args: vec![lit_bool(true)],
                    }),
                    body: vec![],
                    span: span0(),
                },
                Branch {
                    test: Some(Condition {
                        kind: ConditionKind::Unless,
                        args: vec![lit_bool(false)],
                    }),
                    body: vec![],
                    span: span0(),
                },
            ]),
        ),
        (
            "if zero args",
            NodeKind::Conditional(vec![Branch {
                test: Some(Condition {
                    kind: ConditionKind::If,
                    args: vec![],
                }),
                body: vec![],
                span: span0(),
            }]),
        ),
        (
            "if two args",
            NodeKind::Conditional(vec![Branch {
                test: Some(Condition {
                    kind: ConditionKind::If,
                    args: vec![lit_bool(true), lit_bool(false)],
                }),
                body: vec![],
                span: span0(),
            }]),
        ),
        (
            "checked zero args",
            NodeKind::Inline {
                kind: InlineKind::Checked,
                args: vec![],
                raw_args: None,
            },
        ),
        (
            "checked two args",
            NodeKind::Inline {
                kind: InlineKind::Checked,
                args: vec![lit_bool(true), lit_bool(false)],
                raw_args: None,
            },
        ),
        (
            "foreach with empty branch",
            NodeKind::Loop {
                kind: LoopKind::Foreach,
                pattern: Pattern {
                    span: span0(),
                    kind: PatternKind::Binding("x".into()),
                },
                iterable: path_expr("items"),
                body: vec![],
                empty: Some(vec![]),
            },
        ),
        (
            "forelse without empty branch",
            NodeKind::Loop {
                kind: LoopKind::Forelse,
                pattern: Pattern {
                    span: span0(),
                    kind: PatternKind::Binding("x".into()),
                },
                iterable: path_expr("items"),
                body: vec![],
                empty: None,
            },
        ),
        (
            "non-finite float NaN",
            NodeKind::Echo(
                EchoKind::Escaped,
                Expr {
                    span: span0(),
                    kind: ExprKind::Literal(Literal::Float(f64::NAN)),
                },
            ),
        ),
        (
            "non-finite float INF",
            NodeKind::Echo(
                EchoKind::Escaped,
                Expr {
                    span: span0(),
                    kind: ExprKind::Literal(Literal::Float(f64::INFINITY)),
                },
            ),
        ),
        (
            "empty path",
            NodeKind::Echo(
                EchoKind::Escaped,
                Expr {
                    span: span0(),
                    kind: ExprKind::Path(vec![]),
                },
            ),
        ),
        (
            "region node",
            NodeKind::Region(RegionNode {
                kind: "part".into(),
                opener: span0(),
                closer: span0(),
                args: Arc::from([]),
                body: Arc::from([]),
            }),
        ),
        (
            "custom block node",
            NodeKind::Block {
                kind: BlockKind::Custom("lazy".into()),
                args: vec![],
                body: vec![],
            },
        ),
        (
            "custom inline node",
            NodeKind::Inline {
                kind: InlineKind::Custom("badge".into()),
                args: vec![],
                raw_args: None,
            },
        ),
        (
            "custom condition node",
            NodeKind::Conditional(vec![Branch {
                test: Some(Condition {
                    kind: ConditionKind::Custom {
                        name: "feature".into(),
                        negated: false,
                    },
                    args: vec![],
                }),
                body: vec![],
                span: span0(),
            }]),
        ),
        (
            "block expr",
            NodeKind::Echo(
                EchoKind::Escaped,
                Expr {
                    span: span0(),
                    kind: ExprKind::Block(Block {
                        statements: vec![],
                        tail: Some(Box::new(lit_bool(true))),
                    }),
                },
            ),
        ),
        (
            "named argument expr",
            NodeKind::Echo(
                EchoKind::Escaped,
                Expr {
                    span: span0(),
                    kind: ExprKind::NamedArgument {
                        name: "k".into(),
                        value: Box::new(lit_bool(true)),
                    },
                },
            ),
        ),
        (
            "conditional entry expr",
            NodeKind::Echo(
                EchoKind::Escaped,
                Expr {
                    span: span0(),
                    kind: ExprKind::ConditionalEntry {
                        value: Box::new(lit_bool(true)),
                        condition: Box::new(lit_bool(true)),
                    },
                },
            ),
        ),
    ];

    for (label, kind) in malformed_nodes {
        let err = admit_raw(make_program(vec![Node {
            span: span0(),
            kind,
        }]))
        .unwrap_err();
        assert_eq!(
            err.kind,
            FailureKind::Error(ErrorKind::Check),
            "case `{label}`"
        );
    }

    // 4. Exhaustive check of every denied ConditionKind variant.
    for cond in [
        ConditionKind::Isset,
        ConditionKind::Empty,
        ConditionKind::Auth,
        ConditionKind::Guest,
        ConditionKind::Can,
        ConditionKind::Cannot,
        ConditionKind::CanAny,
        ConditionKind::Env,
        ConditionKind::Production,
        ConditionKind::Session,
        ConditionKind::Context,
        ConditionKind::HasSection,
        ConditionKind::SectionMissing,
        ConditionKind::HasStack,
        ConditionKind::Error,
        ConditionKind::Custom {
            name: "x".into(),
            negated: true,
        },
    ] {
        let err = admit_raw(make_program(vec![Node {
            span: span0(),
            kind: NodeKind::Conditional(vec![Branch {
                test: Some(Condition {
                    kind: cond.clone(),
                    args: vec![lit_bool(true)],
                }),
                body: vec![],
                span: span0(),
            }]),
        }]))
        .unwrap_err();
        assert_eq!(
            err.kind,
            FailureKind::Error(ErrorKind::Check),
            "condition {cond:?}"
        );
    }

    // 5. Exhaustive check of every denied InlineKind variant.
    for inline in [
        InlineKind::Extends,
        InlineKind::ExtendsFirst,
        InlineKind::Yield,
        InlineKind::Parent,
        InlineKind::Include,
        InlineKind::IncludeIf,
        InlineKind::IncludeWhen,
        InlineKind::IncludeUnless,
        InlineKind::IncludeFirst,
        InlineKind::IncludeIsolated,
        InlineKind::Each,
        InlineKind::Stack,
        InlineKind::Class,
        InlineKind::Style,
        InlineKind::Csrf,
        InlineKind::Method,
        InlineKind::Json,
        InlineKind::Js,
        InlineKind::Lang,
        InlineKind::Choice,
        InlineKind::Vite,
        InlineKind::ViteReactRefresh,
        InlineKind::Fonts,
        InlineKind::Dump,
        InlineKind::Dd,
        InlineKind::Unset,
        InlineKind::Break,
        InlineKind::Continue,
        InlineKind::Slot,
        InlineKind::Custom("x".into()),
    ] {
        let err = admit_raw(make_program(vec![Node {
            span: span0(),
            kind: NodeKind::Inline {
                kind: inline.clone(),
                args: vec![],
                raw_args: None,
            },
        }]))
        .unwrap_err();
        assert_eq!(
            err.kind,
            FailureKind::Error(ErrorKind::Check),
            "inline {inline:?}"
        );
    }

    // 6. Exhaustive check of every denied BlockKind variant.
    for block in [
        BlockKind::Once,
        BlockKind::Push,
        BlockKind::PushOnce,
        BlockKind::Prepend,
        BlockKind::PrependOnce,
        BlockKind::Fragment,
        BlockKind::Component,
        BlockKind::ComponentFirst,
        BlockKind::Slot,
        BlockKind::Lang,
        BlockKind::Custom("x".into()),
    ] {
        let err = admit_raw(make_program(vec![Node {
            span: span0(),
            kind: NodeKind::Block {
                kind: block.clone(),
                args: vec![],
                body: vec![],
            },
        }]))
        .unwrap_err();
        assert_eq!(
            err.kind,
            FailureKind::Error(ErrorKind::Check),
            "block {block:?}"
        );
    }

    // 7. Exhaustive check of every denied PatternKind variant.
    for pat in [
        PatternKind::Wildcard,
        PatternKind::Literal(Literal::Int(1)),
        PatternKind::Path(vec!["A".into()]),
        PatternKind::Tuple(vec![]),
        PatternKind::List(vec![]),
        PatternKind::Or(vec![]),
    ] {
        let err = admit_raw(make_program(vec![Node {
            span: span0(),
            kind: NodeKind::Loop {
                kind: LoopKind::Foreach,
                pattern: Pattern {
                    span: span0(),
                    kind: pat.clone(),
                },
                iterable: path_expr("items"),
                body: vec![],
                empty: None,
            },
        }]))
        .unwrap_err();
        assert_eq!(
            err.kind,
            FailureKind::Error(ErrorKind::Check),
            "pattern {pat:?}"
        );
    }
}

#[test]
fn diagnostic_is_located_bounded_and_leaks_nothing_when_phase_exhausted() {
    // Exhaust eval work on a multiline CRLF + multibyte source and verify D still locates it.
    let src = "é\r\nβ {{ n.field }}";
    let mut limits = RestrictedLimits::v1();
    limits.eval_work = 1; // guaranteed to exhaust during eval
    let env = env_with(limits);
    let secret = "TOP_SECRET_VALUE_999";
    let data = obj(json!({"n": {"field": secret}}));
    let err = env.render_str(src, &data).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(err.message.len() <= 256);
    assert!(err.message.contains("<inline>:"));
    assert!(!err.message.contains(secret));
    assert!(!err.message.contains("field"));
}

#[test]
fn large_and_tiny_floats_echo_without_truncation_and_respect_output_cap() {
    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    for val in [1e100_f64, 1e-100_f64, f64::MAX, -5e-324_f64] {
        let data = obj(json!({ "v": val }));
        let expected = format!("{val}");
        assert!(
            expected.len() > 64,
            "regression witness must exceed 64 bytes: {expected}"
        );
        let actual = env.render_str("{{ v }}", &data).unwrap();
        assert_eq!(actual, expected);
    }

    // Tight output cap must fail mid-float with restricted.output-limit instead of truncating.
    let mut limits = RestrictedLimits::v1();
    limits.eval_output = 32;
    let tight = env_with(limits);
    let data = obj(json!({ "v": f64::MAX }));
    let err = tight.render_str("{{ v }}", &data).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(
        err.message.contains("restricted.output-limit"),
        "{}",
        err.message
    );
}

#[test]
fn adversarial_directive_backtrack_stays_linear_and_bounded() {
    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    // Payload that previously triggered O(N^2) uncharged scanning in Lexer::directive.
    let mut payload = String::with_capacity(65_536);
    for _ in 0..11_830 {
        payload.push_str("a@x(");
    }
    payload.push_str(" @x(");
    for _ in 0..3_640 {
        payload.push_str("a@x(");
    }
    for _ in 0..3_641 {
        payload.push(')');
    }
    assert!(payload.len() <= RestrictedLimits::v1().max_source_bytes);

    let (res, telemetry) = env.check_str_with_telemetry(&payload);
    assert!(res.is_ok(), "unexpected error: {:?}", res.err());
    assert!(
        telemetry.compile_work <= RestrictedLimits::v1().compile_work,
        "compile_work must stay within budget: {}",
        telemetry.compile_work
    );

    // Repeating back-search directives across the buffer must hit the compile-work cap.
    let mut repeated = String::with_capacity(65_536);
    for _ in 0..4_000 {
        repeated.push_str("a@x(1) ");
    }
    for _ in 0..30 {
        repeated.push_str(" @x(2)");
    }
    let mut tight_limits = RestrictedLimits::v1();
    tight_limits.compile_work = 65_536;
    let tight = env_with(tight_limits);
    let err = tight.check_str(&repeated).unwrap_err();
    assert!(err.limit_kind().is_some());
    assert!(
        err.message.contains("restricted.compile-work-limit"),
        "{}",
        err.message
    );
}

#[test]
fn nested_statement_and_binding_depth_respects_ast_depth_cap() {
    let mut limits = RestrictedLimits::v1();
    limits.max_depth = 12;
    let env = env_with(limits);

    // Postfix chain stays flat in recursion depth (call depth ~3) while building AST height 11,
    // so enclosing statement + block + closure crosses `max_depth = 12` via bottom-up height!
    let deep_expr = format!("a{}", ".b".repeat(10));
    let for_tpl = format!("{{{{ |x| {{ for i in {deep_expr} {{}} }} }}}}");
    let err = env.check_str(&for_tpl).unwrap_err();
    assert!(
        err.limit_kind().is_some() && err.message.contains("restricted.ast-depth-limit"),
        "for iterable must hit ast-depth-limit, got: {err:?}"
    );

    // Deeply nested `let` initializer inside a closure block.
    let let_tpl = format!("{{{{ |x| {{ let a = {deep_expr}; }} }}}}");
    let err = env.check_str(&let_tpl).unwrap_err();
    assert!(
        err.limit_kind().is_some() && err.message.contains("restricted.ast-depth-limit"),
        "let initializer must hit ast-depth-limit, got: {err:?}"
    );

    // Deeply nested `while` condition with empty body.
    let while_tpl = format!("{{{{ |x| {{ while {deep_expr} {{}} }} }}}}");
    let err = env.check_str(&while_tpl).unwrap_err();
    assert!(
        err.limit_kind().is_some() && err.message.contains("restricted.ast-depth-limit"),
        "while condition must hit ast-depth-limit, got: {err:?}"
    );

    // Deeply nested assignment RHS.
    let assign_tpl = format!("{{{{ |x| {{ x = {deep_expr}; }} }}}}");
    let err = env.check_str(&assign_tpl).unwrap_err();
    assert!(
        err.limit_kind().is_some() && err.message.contains("restricted.ast-depth-limit"),
        "assignment rhs must hit ast-depth-limit, got: {err:?}"
    );

    // Deeply nested assignment target (previously clobbered by shallow RHS height).
    let assign_target_tpl = format!("{{{{ |x| {{ {deep_expr} = 1; }} }}}}");
    let err = env.check_str(&assign_target_tpl).unwrap_err();
    assert!(
        err.limit_kind().is_some() && err.message.contains("restricted.ast-depth-limit"),
        "assignment target must hit ast-depth-limit, got: {err:?}"
    );

    // Binding pattern inside `let` still bounded by max_depth (syntax or ast depth).
    let deep_pat = format!("{}a{}", "(".repeat(20), ")".repeat(20));
    let pat_tpl = format!("{{{{ |x| {{ let {deep_pat} = 1; }} }}}}");
    let err = env.check_str(&pat_tpl).unwrap_err();
    assert!(
        err.limit_kind().is_some()
            && (err.message.contains("restricted.ast-depth-limit")
                || err.message.contains("restricted.syntax-depth-limit")),
        "deep binding pattern must hit depth limit, got: {err:?}"
    );
}

#[test]
fn real_compiled_program_with_regions_rejected_by_admit() {
    let compiled = Program::compile(
        INLINE_FILE_ID,
        "@region('hero')hi@endregion",
        &DirectiveTable::default(),
    )
    .expect("region template should compile in full mode");
    let err = admit_raw(Arc::new(compiled)).unwrap_err();
    assert_eq!(err.kind, FailureKind::Error(ErrorKind::Check));
    assert_eq!(err.code, "restricted.side-table");
}

#[test]
fn resolve_cold_matches_line_index_on_crlf_midpoint() {
    let src = "a\r\nb\r\nc";
    let mut meter = CompileMeter::new(RestrictedLimits::v1());
    let index = LineIndex::build(src, &mut meter).unwrap();
    for offset in 0..=src.len() {
        let mut diag_a = PhaseMeter::new(10_000, 10_000, "diag", "diag");
        let mut diag_b = PhaseMeter::new(10_000, 10_000, "diag", "diag");
        assert_eq!(
            resolve_cold(src, offset as u32, &mut diag_a),
            index.resolve(src, offset as u32, &mut diag_b),
            "mismatch at offset {offset}"
        );
    }
}

#[test]
fn index_receiver_checked_before_index_expression() {
    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();
    let data = obj(json!({ "scalar": 42 }));
    let err = env
        .render_str("{{ scalar[missing_idx] }}", &data)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Render);
    assert!(
        err.message.contains("restricted.invalid-index-receiver"),
        "receiver type must be checked before evaluating index: {}",
        err.message
    );
}

#[test]
fn malformed_echo_near_cap_and_invalid_syntax_tokens_remain_bounded() {
    let mut limits = RestrictedLimits::v1();
    limits.compile_work = 4096;
    let env = env_with(limits);

    // Repeated unclosed echo delimiters near the budget cap.
    let unclosed = "{{ ".repeat(200);
    let err = env.check_str(&unclosed).unwrap_err();
    assert!(
        err.limit_kind().is_some() || err.kind == ErrorKind::Parse,
        "unexpected error kind: {err:?}"
    );

    // Stream of invalid inner syntax tokens inside an echo expression.
    let invalid_inner = format!("{{{{ {} }}}}", "@".repeat(5_000));
    let err = env.check_str(&invalid_inner).unwrap_err();
    assert!(
        err.limit_kind().is_some() && err.message.contains("restricted.compile-work-limit"),
        "invalid inner tokens must debit compile work: {err:?}"
    );
}
