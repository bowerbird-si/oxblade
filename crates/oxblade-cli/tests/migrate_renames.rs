//! CLI coverage for opt-in extension renames.
#![allow(clippy::unwrap_used)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use oxblade::{
    engine::Environment, extend::PrefixComponentRender, loader::MemoryLoader,
    value::Value as BladeValue,
};
use serde_json::Value;

fn migrate(root: &Path, input: &str, config: Option<&str>, extra: &[&str]) -> Output {
    fs::write(root.join("view.blade.php"), input).unwrap();
    if let Some(config) = config {
        fs::write(root.join("oxblade-migrate.toml"), config).unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_oxblade"))
        .current_dir(root)
        .args([
            "migrate",
            "view.blade.php",
            "--out",
            "out",
            "--report",
            "report.json",
        ])
        .args(extra)
        .output()
        .unwrap()
}

fn generated(root: &Path, result: Output, pending: u64) -> String {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["pending"], pending, "{report:#}");
    fs::read_to_string(root.join("out/view.blade.html")).unwrap()
}

#[test]
fn livewire_is_explicit_and_both_selectors_produce_identical_bytes() {
    let source = r#"@livewireStyles
<livewire:counter
    :count="$this->count" wire:model.live="query" x-on:click="$wire.increment()"
    x-data="{ example: '<livewire:example />', directive: '@livewireStyles' }"
>
    <livewire:slot name="title">Title</livewire:slot>
</livewire:counter>
<livewire:pages::stats />
@livewire( 'counter', ['count' => $this->count, 'items' => ['a', 'b']] )
@livewire('empty', array())
@livewire('indexed', ['a', 'b'])
@livewireScripts()
@livewireScriptConfig
{{-- @livewireStyles <livewire:comment /> --}}
@verbatim <livewire:literal /> @livewireStyles @endverbatim
@@livewireStyles
<input wire:model="name" x-data="{ foo: $wire.foo }" @livewire="handle()">
<x-stays wire:click="increment" x-show="open" />
<livewire-other:counter /> @livewireUnknown($unchanged)
"#;
    let expected = r#"@oxwireStyles
<oxwire:counter
    :count="this.count" wire:model.live="query" x-on:click="$wire.increment()"
    x-data="{ example: '<livewire:example />', directive: '@livewireStyles' }"
>
    <oxwire:slot name="title">Title</oxwire:slot>
</oxwire:counter>
<oxwire:pages::stats />
@oxwire( 'counter', { count: this.count, items: ['a', 'b'] } )
@oxwire('empty', {})
@oxwire('indexed', { [0]: 'a', [1]: 'b' })
@oxwireScripts()
@oxwireScriptConfig
{{-- @livewireStyles <livewire:comment /> --}}
@verbatim <livewire:literal /> @livewireStyles @endverbatim
@@livewireStyles
<input wire:model="name" x-data="{ foo: $wire.foo }" @livewire="handle()">
<x-stays wire:click="increment" x-show="open" />
<livewire-other:counter /> @livewireUnknown($unchanged)
"#;
    for (config, extra, expected) in [
        (None, &[][..], source),
        (None, &["--preset", "livewire"][..], expected),
        (Some("preset = 'livewire'"), &[][..], expected),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert_eq!(
            generated(root, migrate(root, source, config, extra), 0),
            expected
        );
    }
}

#[test]
fn livewire_output_renders_with_the_target_tag_and_directive_contracts() {
    let source = concat!(
        r#"<livewire:counter :count="$this->count"><livewire:slot name="title">Count</livewire:slot></livewire:counter>"#,
        "@livewire('counter', ['count' => $this->count])",
        "@livewire('empty', [])",
        "@livewireStyles",
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let output = generated(
        root,
        migrate(root, source, None, &["--preset", "livewire"]),
        0,
    );
    // Stand-ins for the target registrations. The CLI does not depend on Oxwire.
    let engine = Environment::builder(MemoryLoader::new())
        .tag_namespace("oxwire", "oxwire")
        .unwrap()
        .component_prefix("oxwire", |_, name, ctx, out| {
            match name {
                "slot" => out.raw(&ctx.slots().text("slot"))?,
                "counter" => {
                    let count = ctx.data()["count"].display()?;
                    out.escaped(&format!("{count}:{}", ctx.slots().text("slot")))?;
                }
                _ => panic!("unexpected component {name}"),
            }
            Ok(PrefixComponentRender::Direct)
        })
        .directive_fn("oxwire", |args, out, _| {
            let BladeValue::Map(props) = args.get(1)? else {
                panic!("expected an object for directive props");
            };
            match args.string(0)? {
                "counter" => assert!(matches!(
                    props.get("count").map(BladeValue::scalar),
                    Some(BladeValue::Int(3))
                )),
                "empty" => assert!(props.is_empty()),
                name => panic!("unexpected component {name}"),
            }
            out.escaped(args.string(0)?)
        })
        .unwrap()
        .directive_fn("oxwireStyles", |_, out, _| out.raw("<style></style>"))
        .unwrap()
        .build();
    let input = serde_json::json!({"this": {"count": 3}});
    let rendered = engine
        .render_str(
            &output,
            [("this".into(), BladeValue::Json(&input["this"]))]
                .into_iter()
                .collect(),
        )
        .unwrap();
    assert_eq!(rendered, "3:Countcounterempty<style></style>");
}

#[test]
fn custom_tables_add_and_override_individual_preset_entries() {
    let config = r#"
[extensions]
directives = ["money"]

[extensions.rename.tag_namespaces]
livewire = "other"
legacy = "custom"

[extensions.rename.directives]
livewire = { to = "customMount", arguments = { maps = [1] } }
say = { to = "speak", arguments = {} }
literal = { to = "stillLiteral" }
"#;
    let source = "<legacy:panel></legacy:panel><livewire:panel /> @livewire([]) @livewireStyles\n\
                  @money($value) @say($value) @literal( $asWritten )\n";
    let expected = "<custom:panel></custom:panel><other:panel /> @customMount({}) @oxwireStyles\n\
                    @money(value) @speak(value) @stillLiteral( $asWritten )\n";
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let result = migrate(root, source, Some(config), &["--preset", "livewire"]);
    assert_eq!(generated(root, result, 0), expected);
}

#[test]
fn unsupported_renamed_arguments_are_reported_with_the_original_call() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = "@livewire('counter', [...$props])";
    let result = migrate(root, source, None, &["--preset", "livewire"]);
    let output = generated(root, result, 1);
    assert!(output.contains("RUST-BLADE-TODO"), "{output}");
    assert!(output.contains(source), "{output}");
    assert!(!output.contains("@oxwire("), "{output}");
}

#[test]
fn config_errors_do_not_create_output() {
    for (config, error) in [
        ("preset = 'not-a-preset'", "unknown variant"),
        (
            "[extensions.rename.tag_namespaces]\nx = 'oxwire'",
            "reserved by Blade",
        ),
        (
            "[extensions.rename.directives]\ntest = { to = 'new', arguments = { maps = [0] } }",
            "start at 1",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let result = migrate(root, "@test([])", Some(config), &[]);
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(error), "{stderr}");
        assert!(!root.join("out").exists());
    }
}

#[test]
fn diff_replays_with_the_preset_on_both_revisions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    let old = concat!(
        "<header>Header</header>\n\n",
        r#"<livewire:counter :count="1" />"#,
        "\n"
    );
    let result = migrate(root, old, None, &["--preset", "livewire"]);
    let initial = generated(root, result, 0);
    git(&["add", "view.blade.php"]);
    git(&["commit", "-qm", "Initial"]);
    let old_sha = git(&["rev-parse", "HEAD"]);
    fs::write(
        root.join("out/view.blade.html"),
        initial.replace("Header", "Hand edit"),
    )
    .unwrap();
    let new = old.replace("count=\"1", "count=\"2");
    fs::write(root.join("view.blade.php"), &new).unwrap();
    git(&["commit", "-qam", "Update"]);
    let new_sha = git(&["rev-parse", "HEAD"]);
    let result = migrate(
        root,
        &new,
        None,
        &[
            "--preset",
            "livewire",
            "--diff",
            &format!("{old_sha}..{new_sha}"),
        ],
    );
    assert_eq!(
        generated(root, result, 0),
        concat!(
            "<header>Hand edit</header>\n\n",
            r#"<oxwire:counter :count="2" />"#,
            "\n"
        )
    );
}

#[test]
fn real_livewire_view_excerpts_migrate_without_pending_work() {
    for (source, expected) in [
        (
            include_str!("fixtures/livewire/pulse-dashboard.blade.php"),
            r#"    <oxwire:pulse.servers cols="full" />

    <oxwire:pulse.usage cols="4" rows="2" />

    <oxwire:pulse.queues cols="4" />
"#,
        ),
        (
            include_str!("fixtures/livewire/starter-profile.blade.php"),
            r#"        {{-- @chisel-email-verification --}}
        @if (php::boolval(this.show_delete_user))
        {{-- @end-chisel-email-verification --}}
            <oxwire:pages::settings.delete-user-form />
        {{-- @chisel-email-verification --}}
        @endif
        {{-- @end-chisel-email-verification --}}
"#,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let result = migrate(root, source, None, &["--preset", "livewire"]);
        assert_eq!(generated(root, result, 0), expected);
    }
}
