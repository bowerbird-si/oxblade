#![allow(missing_docs, clippy::unwrap_used)]

use oxblade::{
    engine::{Environment, Limits, Options},
    error::{ErrorKind, Result},
    extend::{ComponentContext, Output, PrefixComponentRender},
    loader::MemoryLoader,
};
use serde::Deserialize;

#[test]
fn rust_icons_share_once_keys_and_stack_order_with_blade() {
    let template =
        include_str!("../../../conformance/cases/wp39/rust-stack-equivalent/template.blade.html")
            .replace(r#"<x-icon name="bell" />"#, "<x-icon-bell />")
            .replace(r#"<x-icon name="user" />"#, "<x-icon-user />");
    let layout = include_str!(
        "../../../conformance/cases/wp39/rust-stack-equivalent/views/layout.blade.html"
    );
    let expected =
        include_str!("../../../conformance/cases/wp39/rust-stack-equivalent/expected.html");
    let env = Environment::builder(
        MemoryLoader::new()
            .view("page", template)
            .view("layout", layout),
    )
    .component_prefix("icon", |_, name, cx, out| {
        let stacks = cx.stacks();
        stacks.once(&format!("icon:{name}"), || {
            stacks.push("sprites", |out| {
                out.raw(r#"<symbol id=""#)?;
                out.escaped(name)?;
                out.raw(r#"" />"#)
            })
        })?;
        out.raw(r##"<svg><use href="#"##)?;
        out.escaped(name)?;
        out.raw(r#"" /></svg>"#)?;
        Ok(PrefixComponentRender::Direct)
    })
    .build();
    for _ in 0..2 {
        assert_eq!(env.render("page", Default::default()).unwrap(), expected);
    }
}

#[derive(Deserialize, oxblade::Shape)]
struct StackItem {
    text: String,
}

#[oxblade::component("stack-item")]
impl StackItem {
    fn render(&self, cx: &ComponentContext<'_, '_>, _: &mut Output) -> Result<()> {
        cx.stacks()
            .prepend("items", |capture| capture.escaped(&self.text))
    }
}

#[test]
fn class_components_and_function_directives_can_prepend_and_share_once_keys() {
    let env = Environment::builder(MemoryLoader::new())
        .component(StackItem::OXBLADE_COMPONENT)
        .directive_fn("capture", |args, _, cx| {
            let stacks = cx.stacks();
            stacks.once(args.string(0)?, || {
                stacks.prepend("items", |capture| capture.escaped(args.string(1)?))
            })
        })
        .unwrap()
        .build();
    let source = concat!(
        "@once('seen')@endonce\n",
        "@capture('seen', 'skip')",
        "@prepend('items')<b>root</b>@endprepend",
        r#"<x-stack-item text="<item>" />"#,
        "@capture('new', '<first>')",
        "@capture('new', 'skip')",
        "@stack('items')"
    );
    assert_eq!(
        env.render_str(source, Default::default()).unwrap(),
        "&lt;item&gt;&lt;first&gt;<b>root</b>"
    );
}

#[test]
fn rust_stack_output_is_charged_at_capture_and_each_yield() {
    let render = |output, template| {
        Environment::builder(MemoryLoader::new())
            .options(Options {
                limits: Limits {
                    output,
                    ..Limits::default()
                },
                ..Options::default()
            })
            .directive_fn("capture", |_, _, cx| {
                cx.stacks().push("items", |capture| capture.escaped("<"))
            })
            .unwrap()
            .build()
            .render_str(template, Default::default())
    };
    assert_eq!(render(9, "@capture()").unwrap(), "");
    assert_eq!(render(13, "@capture()@stack('items')").unwrap(), "&lt;");
    assert_eq!(
        render(17, "@capture()@stack('items')@stack('items')").unwrap(),
        "&lt;&lt;"
    );
    for (limit, template) in [
        (8, "@capture()"),
        (12, "@capture()@stack('items')"),
        (16, "@capture()@stack('items')@stack('items')"),
    ] {
        assert_eq!(render(limit, template).unwrap_err().kind, ErrorKind::Limit);
    }
}
