#![allow(missing_docs, clippy::unwrap_used)]

use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use laravel::{
    Application,
    config::{Config, Env},
    foundation::ServiceProvider,
    testing::MakesConsoleRequests,
};
use oxblade::{
    check::Signature,
    engine::{EnvironmentBuilder, RestrictedPolicy},
    shape::TypeDesc,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider, register_blade_extensions};

struct AppExtensions(Arc<AtomicUsize>);

impl ServiceProvider for AppExtensions {
    fn config(&self, config: &mut Config, _: &Env) {
        let calls = Arc::clone(&self.0);
        register_blade_extensions(config, move |builder, _| {
            let calls = Arc::clone(&calls);
            builder
                .directive_fn_with_signature(
                    "app_badge",
                    move |args, out, _| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        out.escaped(args.string(0)?)
                    },
                    Signature::new(vec![TypeDesc::String], TypeDesc::Null),
                )
                .unwrap()
        });
    }
}

fn app_with_extensions(root: &Path, calls: Arc<AtomicUsize>) -> Application {
    Application::configure()
        .for_testing(root)
        .with_providers(move |providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
            providers.add(AppExtensions(calls));
        })
        .create()
}

#[tokio::test]
async fn blade_check_restricted_accepts_valid_files_and_rejects_forbidden_ones() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let app = app_with_extensions(root.path(), Arc::clone(&calls));

    let good = root.path().join("good.blade.html");
    fs::write(
        &good,
        "@if(ready)<p>{{ name }}</p>@foreach(x in rows)[{{ x }}]@endforeach @endif",
    )
    .unwrap();

    let cmd = app
        .command(&format!("blade:check --restricted {}", good.display()))
        .await;
    cmd.assert_successful();
    cmd.assert_output_contains("Checked 1 restricted Blade templates");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Rejected file reports the exact same policy code and location as RestrictedEnvironment::check_str.
    let bad_src = "é\r\nβ {!! name !!}";
    let bad = root.path().join("bad.blade.html");
    fs::write(&bad, bad_src).unwrap();
    let expected = EnvironmentBuilder::restricted(RestrictedPolicy::v1())
        .build()
        .check_str(bad_src)
        .unwrap_err();

    let cmd = app
        .command(&format!(
            "blade:check --restricted {} {}",
            good.display(),
            bad.display()
        ))
        .await;
    cmd.assert_failed();
    cmd.assert_output_contains("bad.blade.html");
    cmd.assert_output_contains(&expected.message);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn blade_check_restricted_does_not_inherit_app_registrations_and_caps_reads() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let app = app_with_extensions(root.path(), Arc::clone(&calls));

    // App-registered custom directive is NOT recognized as a directive in restricted mode
    // (stays literal text because restricted uses only built-in Blade directive recognition)
    // and never invokes the application callback; built-in @class and component tags are rejected.
    let class_file = root.path().join("class.blade.html");
    fs::write(&class_file, "@class('btn')").unwrap();
    let cmd = app
        .command(&format!(
            "blade:check --restricted {}",
            class_file.display()
        ))
        .await;
    cmd.assert_failed();
    cmd.assert_output_contains("restricted.inline-class at <inline>:1:1");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Oversized file (> 64 KiB) is capped while reading and rejected cleanly.
    let huge = root.path().join("huge.blade.html");
    fs::write(&huge, "a".repeat(64 * 1024 + 1024)).unwrap();
    let cmd = app
        .command(&format!("blade:check --restricted {}", huge.display()))
        .await;
    cmd.assert_failed();
    cmd.assert_output_contains("restricted.source-size-limit at <inline>:1:1");

    // Invalid UTF-8 file is rejected cleanly.
    let bad_utf8 = root.path().join("bad_utf8.blade.html");
    fs::write(&bad_utf8, [0xffu8, 0xfe, 0xfd]).unwrap();
    let cmd = app
        .command(&format!("blade:check --restricted {}", bad_utf8.display()))
        .await;
    cmd.assert_failed();
    cmd.assert_output_contains("restricted.invalid-utf8");
}
