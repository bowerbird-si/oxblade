#![allow(missing_docs)]

use std::{
    mem::{align_of, size_of},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
};

use oxblade::{
    check::Signature, engine::Environment, error::Result, extend::DirectiveArgs,
    loader::MemoryLoader, shape::TypeDesc, value::Value,
};

#[test]
fn inline_labels_keep_source_order_duplicates_spans_and_positional_access() -> Result<()> {
    const SOURCE: &str = "@badge('é', name: 'x' + 'y', 7, name: outer(inner: pair(left: 2, 3)))";
    let env = Environment::builder(MemoryLoader::new())
        .helper(
            "pair",
            Arc::new(|args| match args {
                [Value::Int(first), Value::Int(second)] => Ok(Value::Int(first * 10 + second)),
                _ => panic!("expected two integer values"),
            }),
        )
        .helper(
            "outer",
            Arc::new(|args| match args {
                [Value::Int(value)] => Ok(Value::Int(value * 2)),
                _ => panic!("expected one integer value"),
            }),
        )
        .directive_fn("badge", |args, out, _| {
            assert_eq!(args.values().len(), 4);
            assert_eq!(args.string(0)?, "é");
            assert_eq!(args.string(1)?, "xy");
            assert_eq!(args.integer(2)?, 7);
            assert_eq!(args.integer(3)?, 46);
            assert!(std::ptr::eq(args.get(2)?, &args.values()[2]));
            assert!(std::ptr::eq(args.date(2)?, args.get(2)?));
            assert_eq!(
                args.get(4).err().map(|error| error.message),
                Some("missing directive argument 4".into())
            );
            assert_eq!(
                args.iter_labeled()
                    .map(|(label, _)| label)
                    .collect::<Vec<_>>(),
                [None, Some("name"), None, Some("name")]
            );
            let spanned: Vec<_> = args.iter_spanned().collect();
            for ((_, value, span), (expected, positional)) in spanned.iter().zip(
                [
                    "'é'",
                    "name: 'x' + 'y'",
                    "7",
                    "name: outer(inner: pair(left: 2, 3))",
                ]
                .into_iter()
                .zip(args.values()),
            ) {
                assert!(std::ptr::eq(*value, positional));
                assert_eq!(span.slice(SOURCE), Some(expected));
            }
            out.escaped(args.string(1)?)
        })?
        .build();
    assert_eq!(env.render_str(SOURCE, Default::default())?, "xy");
    assert_eq!(
        size_of::<DirectiveArgs<'_, '_>>(),
        size_of::<&[Value<'_>]>()
    );
    assert_eq!(
        align_of::<DirectiveArgs<'_, '_>>(),
        align_of::<&[Value<'_>]>()
    );
    Ok(())
}

#[test]
fn inline_and_block_signatures_share_labels_without_changing_render_order() -> Result<()> {
    const SOURCE: &str = concat!(
        "@noargs()<p>@wrap(first: next(), next())\n",
        "@inner(second: next())@leaf(leaf: next())@endinner\n",
        "@endwrap\n</p>@endnoargs"
    );
    let calls = Arc::new(AtomicI64::new(0));
    let count = Arc::clone(&calls);
    let env = Environment::builder(MemoryLoader::new())
        .helper(
            "next",
            Arc::new(move |_| Ok(Value::Int(count.fetch_add(1, Ordering::SeqCst)))),
        )
        .directive_fn_with_signature(
            "leaf",
            |args, out, _| {
                assert_eq!(
                    args.iter_labeled()
                        .map(|(label, _)| label)
                        .collect::<Vec<_>>(),
                    [Some("leaf")]
                );
                out.raw(&args.integer(0)?.to_string())
            },
            Signature::new(vec![TypeDesc::Int], TypeDesc::Null),
        )?
        .block_directive_fn("wrap", "endwrap", |args, body, out, _| {
            assert_eq!(
                args.iter_labeled()
                    .map(|(label, _)| label)
                    .collect::<Vec<_>>(),
                [Some("first"), None]
            );
            assert_eq!(
                args.iter_spanned()
                    .map(|(_, _, span)| span.slice(SOURCE))
                    .collect::<Vec<_>>(),
                [Some("first: next()"), Some("next()")]
            );
            out.raw(&format!("{}{}[", args.integer(0)?, args.integer(1)?))?;
            out.raw(body.as_str())?;
            out.raw("]")
        })?
        .block_directive_fn_with_signature(
            "inner",
            "endinner",
            |args, body, out, _| {
                assert_eq!(
                    args.iter_labeled()
                        .map(|(label, _)| label)
                        .collect::<Vec<_>>(),
                    [Some("second")]
                );
                out.raw(&args.integer(0)?.to_string())?;
                out.raw(body.as_str())
            },
            Signature::new(vec![TypeDesc::Int], TypeDesc::Null),
        )?
        .block_directive_fn("noargs", "endnoargs", |args, body, out, _| {
            assert!(args.values().is_empty());
            assert!(args.iter_labeled().next().is_none());
            assert!(args.iter_spanned().next().is_none());
            out.raw(body.as_str())
        })?
        .build();
    assert_eq!(env.render_str(SOURCE, Default::default())?, "<p>01[23]</p>");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    Ok(())
}

#[test]
fn labels_do_not_add_evaluation_depth() -> Result<()> {
    let env = Environment::builder(MemoryLoader::new())
        .directive_fn("number", |args, out, _| {
            out.raw(&args.integer(0)?.to_string())
        })?
        .build();
    let expression = "1+".repeat(47) + "1";
    for argument in [expression.clone(), format!("value: {expression}")] {
        assert_eq!(
            env.render_str(&format!("@number({argument})"), Default::default())?,
            "48"
        );
    }
    Ok(())
}
