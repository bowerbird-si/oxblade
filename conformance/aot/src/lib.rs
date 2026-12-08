//! Dual-mode AOT vs runtime Blade conformance and security tests.
//!
//! Every view under `views/` is compiled ahead of time by `build.rs` using `oxblade::aot::Builder`,
//! and tested byte-for-byte against `oxblade::engine::Environment` loading the exact same files.

oxblade::include_compiled_templates!();

#[cfg(test)]
mod tests {
    use std::{borrow::Cow, path::Path};

    use oxblade::{
        aot::{AotBudget, CompiledTemplate},
        engine::{Environment, Limits, Options},
        error::ErrorKind,
        loader::FilesystemLoader,
        shape::Html,
        value::{Value, ValueMap},
    };
    use serde::Serialize;

    fn runtime_env() -> Environment<FilesystemLoader> {
        let views_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("views");
        Environment::builder(FilesystemLoader::new(views_dir)).build()
    }

    fn runtime_env_no_double_encode() -> Environment<FilesystemLoader> {
        let views_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("views");
        let mut opts = Options::default();
        opts.double_encode = false;
        Environment::builder(FilesystemLoader::new(views_dir))
            .options(opts)
            .build()
    }

    fn json_to_map(val: &serde_json::Value) -> ValueMap<'_> {
        let mut map = ValueMap::new();
        if let Some(obj) = val.as_object() {
            for (k, v) in obj {
                map.insert(k.clone(), Value::Json(v));
            }
        }
        map
    }

    // -------------------------------------------------------------------------
    // 1. Plain text, comments, @verbatim
    // -------------------------------------------------------------------------
    struct PlainView;
    bind_template!(PlainView => "plain");

    #[test]
    fn dual_mode_plain_text_comments_verbatim() {
        let aot = PlainView
            .render()
            .unwrap_or_else(|e| panic!("aot failed: {e}"));
        let rt = runtime_env()
            .render("plain", ValueMap::new())
            .unwrap_or_else(|e| panic!("runtime failed: {e}"));
        assert_eq!(aot, rt);
        assert!(aot.contains("Keep {{ raw_literal }} and @if(untouched) verbatim!"));
        assert!(!aot.contains("Hidden template comment"));
    }

    // -------------------------------------------------------------------------
    // 2. Escaping, legacy {{{ }}}, trusted Html {!! !!}, Option, ??, e(), nl2br()
    // -------------------------------------------------------------------------
    struct EscapingView {
        text: String,
        legacy: String,
        trusted: Html,
        opt: Option<String>,
        present: Option<String>,
        flag: bool,
        count: i64,
        ratio: f64,
        multiline: String,
    }
    bind_template!(EscapingView => "escaping");

    #[test]
    fn dual_mode_escaping_and_double_encode() {
        let view = EscapingView {
            text: "<script>&\"'already &amp;".to_owned(),
            legacy: "&amp; <b>bold</b>".to_owned(),
            trusted: Html::new("<strong>ok</strong>"),
            opt: None,
            present: Some("Alice & Bob".to_owned()),
            flag: true,
            count: -42,
            ratio: 3.5,
            multiline: "line1 <x>\nline2\r\nline3".to_owned(),
        };

        let make_map = || {
            let mut m = ValueMap::new();
            m.insert("text".into(), Value::Str(Cow::Borrowed(view.text.as_str())));
            m.insert(
                "legacy".into(),
                Value::Str(Cow::Borrowed(view.legacy.as_str())),
            );
            m.insert(
                "trusted".into(),
                Value::Html(Cow::Borrowed(view.trusted.as_str())),
            );
            m.insert("opt".into(), Value::Null);
            m.insert("present".into(), Value::Str(Cow::Borrowed("Alice & Bob")));
            m.insert("flag".into(), Value::Bool(view.flag));
            m.insert("count".into(), Value::Int(view.count));
            m.insert("ratio".into(), Value::Float(view.ratio));
            m.insert(
                "multiline".into(),
                Value::Str(Cow::Borrowed(view.multiline.as_str())),
            );
            m
        };

        // Default double_encode = true
        let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
        let rt = runtime_env()
            .render("escaping", make_map())
            .unwrap_or_else(|e| panic!("runtime failed: {e}"));
        assert_eq!(aot, rt);

        // double_encode = false (while {{{ }}} still double-encodes)
        let mut aot_no_de = String::new();
        let mut budget = AotBudget::default().with_double_encode(false);
        view.render_into(&mut aot_no_de, &mut budget)
            .unwrap_or_else(|e| panic!("aot no_de failed: {e}"));
        let rt_no_de = runtime_env_no_double_encode()
            .render("escaping", make_map())
            .unwrap_or_else(|e| panic!("runtime no_de failed: {e}"));
        assert_eq!(aot_no_de, rt_no_de);
    }

    // -------------------------------------------------------------------------
    // 3. Conditionals (@if/@elseif/@else/@unless/@isset/@empty + comparisons)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct ConditionalsView {
        active: bool,
        count: i64,
        role: String,
        present: Option<String>,
        missing: Option<String>,
        zero_str: String,
        empty_str: String,
        zero_num: i64,
        false_flag: bool,
        empty_list: Vec<String>,
        non_empty: Vec<String>,
    }
    bind_template!(ConditionalsView => "conditionals");

    #[test]
    fn dual_mode_conditionals() {
        for (active, count, role) in [(true, 5, "user"), (false, 0, "admin"), (false, -1, "guest")]
        {
            let view = ConditionalsView {
                active,
                count,
                role: role.to_owned(),
                present: Some("yes".to_owned()),
                missing: None,
                zero_str: "0".to_owned(),
                empty_str: String::new(),
                zero_num: 0,
                false_flag: false,
                empty_list: Vec::new(),
                non_empty: vec!["a".to_owned(), "b".to_owned()],
            };
            let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
            let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
            let rt = runtime_env()
                .render("conditionals", json_to_map(&json))
                .unwrap_or_else(|e| panic!("runtime failed: {e}"));
            assert_eq!(aot, rt, "mismatch for ({active}, {count}, {role})");
        }
    }

    // -------------------------------------------------------------------------
    // 4. @switch / @case / @break / @default (with fall-through)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct SwitchView {
        role: String,
    }
    bind_template!(SwitchView => "switch");

    #[test]
    fn dual_mode_switch_including_fallthrough() {
        for role in ["owner", "admin", "guest", "unknown"] {
            let view = SwitchView {
                role: role.to_owned(),
            };
            let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
            let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
            let rt = runtime_env()
                .render("switch", json_to_map(&json))
                .unwrap_or_else(|e| panic!("runtime failed: {e}"));
            assert_eq!(aot, rt, "switch mismatch for role={role}");
        }
    }

    // -------------------------------------------------------------------------
    // 5. Loops (@foreach + loop.*, @forelse, @for, @while, @break/@continue)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct Group {
        items: Vec<String>,
    }

    #[derive(Serialize)]
    struct LoopsView {
        groups: Vec<Group>,
        empty_items: Vec<String>,
        limit: i64,
    }
    bind_template!(LoopsView => "loops");

    #[test]
    fn dual_mode_loops_and_loop_metadata() {
        let view = LoopsView {
            groups: vec![
                Group {
                    items: vec![
                        "alpha".to_owned(),
                        "skip".to_owned(),
                        "beta".to_owned(),
                        "stop".to_owned(),
                        "after".to_owned(),
                    ],
                },
                Group {
                    items: vec!["gamma".to_owned()],
                },
            ],
            empty_items: Vec::new(),
            limit: 4,
        };
        let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
        let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
        let rt = runtime_env()
            .render("loops", json_to_map(&json))
            .unwrap_or_else(|e| panic!("runtime failed: {e}"));
        assert_eq!(aot, rt);
    }

    // -------------------------------------------------------------------------
    // 6. Layouts (@extends, @section/@show/@append/@overwrite, @yield, @parent)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct LayoutChildView {
        page_title: String,
        user_name: String,
    }
    bind_template!(LayoutChildView => "layout_child");

    #[test]
    fn dual_mode_layouts_and_sections() {
        let view = LayoutChildView {
            page_title: "Dashboard <Beta>".to_owned(),
            user_name: "Alice & Co".to_owned(),
        };
        let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
        let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
        let rt = runtime_env()
            .render("layout_child", json_to_map(&json))
            .unwrap_or_else(|e| panic!("runtime failed: {e}"));
        assert_eq!(aot, rt);
    }

    // -------------------------------------------------------------------------
    // 7. Includes (@include*, @each, @once across repeated includes)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct IncludesView {
        prefix: String,
        show_extra: bool,
        items: Vec<String>,
        empty_items: Vec<String>,
    }
    bind_template!(IncludesView => "includes");

    #[test]
    fn dual_mode_includes_each_and_once() {
        for show_extra in [true, false] {
            let view = IncludesView {
                prefix: "p".to_owned(),
                show_extra,
                items: vec!["x".to_owned(), "y".to_owned()],
                empty_items: Vec::new(),
            };
            let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
            let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
            let rt = runtime_env()
                .render("includes", json_to_map(&json))
                .unwrap_or_else(|e| panic!("runtime failed: {e}"));
            assert_eq!(aot, rt, "includes mismatch for show_extra={show_extra}");
        }
    }

    // -------------------------------------------------------------------------
    // 8. Stacks (@push, @prepend, @pushOnce, @pushIf, @stack, @hasStack)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct StacksView {
        extra_script: bool,
    }
    bind_template!(StacksView => "stacks");

    #[test]
    fn dual_mode_stacks() {
        for extra_script in [true, false] {
            let view = StacksView { extra_script };
            let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
            let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
            let rt = runtime_env()
                .render("stacks", json_to_map(&json))
                .unwrap_or_else(|e| panic!("runtime failed: {e}"));
            assert_eq!(aot, rt, "stacks mismatch for extra_script={extra_script}");
        }
    }

    // -------------------------------------------------------------------------
    // 9. Anonymous components (<x-card>, <x-badge>, @props, slots, attributes)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct ComponentsPageView {
        name: String,
        is_hi: bool,
        id: i64,
    }
    bind_template!(ComponentsPageView => "components_page");

    #[test]
    fn dual_mode_anonymous_components() {
        let view = ComponentsPageView {
            name: "Ada <Lovelace> & Co".to_owned(),
            is_hi: true,
            id: 7,
        };
        let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
        let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
        let rt = runtime_env()
            .render("components_page", json_to_map(&json))
            .unwrap_or_else(|e| panic!("runtime failed: {e}"));
        assert_eq!(aot, rt);
    }

    // -------------------------------------------------------------------------
    // 10. HTML directives (@class, @style, @checked..@bool, @json, @js, @let/@php)
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct Payload {
        label: String,
        nums: Vec<i64>,
    }

    #[derive(Serialize)]
    struct HtmlDirectivesView {
        active: bool,
        payload: Payload,
        a: i64,
        b: i64,
    }
    bind_template!(HtmlDirectivesView => "html_directives");

    #[test]
    fn dual_mode_html_directives_and_json_js() {
        for active in [true, false] {
            let view = HtmlDirectivesView {
                active,
                payload: Payload {
                    label: "</script>&'\"hi".to_owned(),
                    nums: vec![1, 2, 3],
                },
                a: 10,
                b: 5,
            };
            let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
            let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
            let rt = runtime_env()
                .render("html_directives", json_to_map(&json))
                .unwrap_or_else(|e| panic!("runtime failed: {e}"));
            assert_eq!(aot, rt, "html_directives mismatch for active={active}");
        }
    }

    // -------------------------------------------------------------------------
    // 11. Rust keyword identifiers + render_template! / render_template_into!
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct KeywordsView {
        r#type: String,
        r#ref: String,
        r#fn: String,
    }
    bind_template!(KeywordsView => "rust_keywords");

    struct BorrowedSwitchView<'a> {
        role: &'a str,
    }
    bind_template!(impl<'a> BorrowedSwitchView<'a> => "switch");

    #[test]
    fn dual_mode_rust_keywords_and_inline_macros() {
        let view = KeywordsView {
            r#type: "button".to_owned(),
            r#ref: "main".to_owned(),
            r#fn: "submit".to_owned(),
        };
        let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
        let mut map = ValueMap::new();
        map.insert("type".into(), Value::Str(Cow::Borrowed("button")));
        map.insert("ref".into(), Value::Str(Cow::Borrowed("main")));
        map.insert("fn".into(), Value::Str(Cow::Borrowed("submit")));
        let rt = runtime_env()
            .render("rust_keywords", map)
            .unwrap_or_else(|e| panic!("runtime failed: {e}"));
        assert_eq!(aot, rt);

        // Borrowed lifetime-parameterized bind_template!(impl<'a> ...) + render_template! + render_template_into!
        let borrowed = BorrowedSwitchView { role: "guest" }
            .render()
            .unwrap_or_else(|e| panic!("borrowed render failed: {e}"));
        let direct = render_template!("switch", role = "guest")
            .unwrap_or_else(|e| panic!("render_template! failed: {e}"));
        let mut into_buf = String::new();
        let mut budget = AotBudget::default();
        render_template_into!("switch", &mut into_buf, &mut budget, role = "guest")
            .unwrap_or_else(|e| panic!("render_template_into! failed: {e}"));
        assert_eq!(borrowed, direct);
        assert_eq!(direct, into_buf);
        assert!(direct.contains("<span>guest</span>"));
    }

    // -------------------------------------------------------------------------
    // 12. Runtime resource limits (output cap & iteration cap)
    // -------------------------------------------------------------------------
    #[test]
    fn aot_enforces_runtime_output_and_iteration_limits() {
        let view = LoopsView {
            groups: vec![Group {
                items: (0..100).map(|i| format!("item-{i}")).collect(),
            }],
            empty_items: Vec::new(),
            limit: 5,
        };

        let mut tight_output = Limits::default();
        tight_output.output = 64;
        let err = view.render_with_limits(tight_output).err();
        assert!(err.is_some(), "expected output limit error");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Limit);
        }

        let mut tight_iters = Limits::default();
        tight_iters.iterations = 10;
        let err = view.render_with_limits(tight_iters).err();
        assert!(err.is_some(), "expected iteration limit error");
        if let Some(err) = err {
            assert_eq!(err.kind, ErrorKind::Limit);
        }
    }

    // -------------------------------------------------------------------------
    // 13. Compile-time security boundary: `{!! plain_string !!}` fails to compile
    // -------------------------------------------------------------------------
    #[test]
    fn raw_echo_rejects_untrusted_string_at_compile_time() {
        use std::{collections::BTreeMap, fs, process::Command};

        let mut map = BTreeMap::new();
        map.insert("bad".to_owned(), "<div>{!! untrusted !!}</div>".to_owned());
        let generated = oxblade::aot::compile_views(&map)
            .unwrap_or_else(|e| panic!("compile_views failed: {e}"));

        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let dir = tmp.path();
        // Build a minimal offline crate referencing the local oxblade crate so this test works
        // across both classic and Cargo 1.99 build-dir layouts without probing target internals.
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap_or_else(|e| panic!("canonicalize workspace root: {e}"));
        let oxblade_crate = workspace_root.join("crates/oxblade");
        let _ = fs::create_dir_all(dir.join("src"));
        let cargo_toml = format!(
            "[package]\nname = \"aot-compile-fail-check\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\noxblade = {{ path = {:?}, default-features = false }}\n",
            oxblade_crate
        );
        let _ = fs::write(dir.join("Cargo.toml"), cargo_toml);
        let _ = fs::copy(workspace_root.join("Cargo.lock"), dir.join("Cargo.lock"));
        let src_path = dir.join("src/main.rs");
        let source = format!(
            "{generated}\nstruct Bad {{ untrusted: String }}\nbind_template!(Bad => \"bad\");\nfn main() {{ let _ = oxblade::aot::CompiledTemplate::render(&Bad {{ untrusted: String::new() }}); }}\n"
        );
        let _ = fs::write(&src_path, source);

        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let output = Command::new(cargo)
            .arg("check")
            .arg("--manifest-path")
            .arg(dir.join("Cargo.toml"))
            .arg("--offline")
            .arg("-j")
            .arg("2")
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .env("CARGO_INCREMENTAL", "0")
            .output()
            .unwrap_or_else(|e| panic!("failed to invoke cargo check: {e}"));

        assert!(
            !output.status.success(),
            "expected `{{!! untrusted !!}}` with String to fail rustc type-checking!"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("AotRaw"),
            "expected AotRaw trait-bound error, got:\n{stderr}"
        );
    }

    // -------------------------------------------------------------------------
    // 14. Advanced layouts: 3-level @parent, @push inside @section, conditional
    //     @section, and trimmed @hasSection semantics
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct LayoutAdvancedView {
        label: String,
        show_extra: bool,
    }
    bind_template!(LayoutAdvancedView => "layout_advanced");

    #[test]
    fn dual_mode_layout_advanced_sections_and_stacks() {
        for show_extra in [true, false] {
            let view = LayoutAdvancedView {
                label: "hi".to_owned(),
                show_extra,
            };
            let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
            let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
            let rt = runtime_env()
                .render("layout_advanced", json_to_map(&json))
                .unwrap_or_else(|e| panic!("runtime failed: {e}"));
            assert_eq!(
                aot, rt,
                "layout_advanced mismatch for show_extra={show_extra}"
            );
            assert!(aot.contains("<head><script src=\"from-section.js\"></script></head>"));
            assert!(aot.contains("[G [M [B]]]"));
        }
    }

    // -------------------------------------------------------------------------
    // 15. Advanced @switch: @default before @case, nested @foreach + @break(2),
    //     and @continue exiting @switch
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct SwitchAdvancedView {
        mode: String,
        nums: Vec<i64>,
    }
    bind_template!(SwitchAdvancedView => "switch_advanced");

    #[test]
    fn dual_mode_switch_advanced_break_continue_and_default_order() {
        for mode in ["alpha", "beta", "gamma", "other"] {
            let view = SwitchAdvancedView {
                mode: mode.to_owned(),
                nums: vec![1, 2, 3],
            };
            let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
            let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
            let rt = runtime_env()
                .render("switch_advanced", json_to_map(&json))
                .unwrap_or_else(|e| panic!("runtime failed: {e}"));
            assert_eq!(aot, rt, "switch_advanced mismatch for mode={mode}");
        }
    }

    // -------------------------------------------------------------------------
    // 16. Round-2 parity: blank/empty/filled, @includeIsolated, @each key+raw|,
    //     map/pair @foreach, loop in included partial, advanced components,
    //     @json flags & depth, @let(mut (a, b)) and None comparisons
    // -------------------------------------------------------------------------
    #[derive(Serialize)]
    struct ParityRound2View {
        zero_num: i64,
        zero_str: String,
        false_flag: bool,
        spaces: String,
        opt_none: Option<i64>,
        opt_some: Option<i64>,
        greeting: String,
        items: Vec<String>,
        empty_items: Vec<String>,
        map: indexmap::IndexMap<String, String>,
        payload: Payload,
    }
    bind_template!(ParityRound2View => "parity_round2");

    #[test]
    fn dual_mode_round2_parity() {
        let mut map = indexmap::IndexMap::new();
        map.insert("k1".to_owned(), "v1".to_owned());
        map.insert("k2".to_owned(), "v2".to_owned());

        let view = ParityRound2View {
            zero_num: 0,
            zero_str: "0".to_owned(),
            false_flag: false,
            spaces: "  \t\n ".to_owned(),
            opt_none: None,
            opt_some: Some(42),
            greeting: "hello".to_owned(),
            items: vec!["a".to_owned(), "b".to_owned()],
            empty_items: Vec::new(),
            map,
            payload: Payload {
                label: "ok".to_owned(),
                nums: vec![1, 2],
            },
        };
        let json = serde_json::to_value(&view).unwrap_or_else(|e| panic!("{e}"));
        let aot = view.render().unwrap_or_else(|e| panic!("aot failed: {e}"));
        let rt = runtime_env()
            .render("parity_round2", json_to_map(&json))
            .unwrap_or_else(|e| panic!("runtime failed: {e}"));
        assert_eq!(aot, rt);
    }

    // -------------------------------------------------------------------------
    // 17. Checked indexing and arithmetic return ErrorKind::Render, never panic
    // -------------------------------------------------------------------------
    struct CheckedOpsView {
        op: &'static str,
        items: Vec<String>,
        idx: i64,
        a: i64,
        b: i64,
    }
    bind_template!(CheckedOpsView => "checked_ops");

    #[test]
    fn aot_checked_ops_return_render_error_instead_of_panicking() {
        let cases = [
            CheckedOpsView {
                op: "index",
                items: vec!["a".to_owned()],
                idx: 99,
                a: 0,
                b: 1,
            },
            CheckedOpsView {
                op: "index",
                items: vec!["a".to_owned()],
                idx: -1,
                a: 0,
                b: 1,
            },
            CheckedOpsView {
                op: "div",
                items: Vec::new(),
                idx: 0,
                a: 10,
                b: 0,
            },
            CheckedOpsView {
                op: "div",
                items: Vec::new(),
                idx: 0,
                a: i64::MIN,
                b: -1,
            },
            CheckedOpsView {
                op: "rem",
                items: Vec::new(),
                idx: 0,
                a: 10,
                b: 0,
            },
            CheckedOpsView {
                op: "add",
                items: Vec::new(),
                idx: 0,
                a: i64::MAX,
                b: 1,
            },
        ];
        for (i, case) in cases.iter().enumerate() {
            let err = case.render().err();
            assert_eq!(
                err.map(|e| e.kind),
                Some(ErrorKind::Render),
                "case {i} ({}) must return ErrorKind::Render",
                case.op
            );
        }
    }
}
