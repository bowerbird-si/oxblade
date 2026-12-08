#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::{Error, ErrorKind},
    loader::MemoryLoader,
};

fn render(output: usize, expansion: usize, template: &str) -> oxblade::error::Result<String> {
    Environment::builder(MemoryLoader::new())
        .options(
            Options::default().with_limits(
                Limits::default()
                    .with_output(output)
                    .with_expansion(expansion),
            ),
        )
        .directive_fn("capture", |args, _, cx| {
            cx.stacks().prepend(args.string(0)?, |_| Ok(()))
        })
        .unwrap()
        .directive_fn("mark", |args, _, cx| {
            cx.stacks().once(args.string(0)?, || Ok(()))
        })
        .unwrap()
        .directive_fn("poisoned_capture", |_, _, cx| {
            cx.stacks().push("abcd", |_| {
                Err(Error::new(ErrorKind::Render, "capture must not run", None))
            })
        })
        .unwrap()
        .directive_fn("capture_many", |_, _, cx| {
            for name in ["a", "b", "c", "d"] {
                cx.stacks().push(name, |_| Ok(()))?;
            }
            Ok(())
        })
        .unwrap()
        .build()
        .render_str(template, Default::default())
}

#[test]
fn rust_and_template_empty_captures_spend_the_same_expansion_budget() {
    let source = "@push('a')\n@endpush\n@capture('b')@prepend('a')\n@endprepend";
    assert_eq!(render(64, 3, source).unwrap(), "");
    assert_eq!(render(64, 2, source).unwrap_err().kind, ErrorKind::Limit);
    assert_eq!(render(4, 4, "@capture_many()").unwrap(), "");
    assert_eq!(
        render(4, 3, "@capture_many()").unwrap_err().kind,
        ErrorKind::Limit
    );
    assert_eq!(
        render(64, 1, "@capture('a')@poisoned_capture()")
            .unwrap_err()
            .kind,
        ErrorKind::Limit,
    );
}

#[test]
fn stack_name_and_once_key_bytes_are_charged_before_capture() {
    let source = "@push('abcd')\n@endpush\n@mark('efgh')@once('ijk')\n@endonce";
    assert_eq!(render(11, 3, source).unwrap(), "");
    assert_eq!(render(10, 3, source).unwrap_err().kind, ErrorKind::Limit);
    assert_eq!(
        render(3, 5, "@poisoned_capture()").unwrap_err().kind,
        ErrorKind::Limit,
    );
}

#[test]
fn once_only_charges_new_keys_and_source_keys_still_charge_an_entry() {
    let source = "@mark('ab')@once('ab')\n@endonce\n@mark('ab')@once\n@endonce";
    assert_eq!(render(2, 2, source).unwrap(), "");
    assert_eq!(render(2, 1, source).unwrap_err().kind, ErrorKind::Limit);
}
