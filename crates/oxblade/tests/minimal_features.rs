//! Integration tests exercising the core engine with `--no-default-features`.

use std::collections::BTreeMap;

use oxblade::{
    TemplateData,
    engine::Environment,
    error::Result,
    loader::MemoryLoader,
    translate::{JsonTranslator, Number},
    value::{Value, ValueMap},
};

#[test]
fn minimal_core_rendering_loops_components_layouts_and_escapes() -> Result<()> {
    let loader = MemoryLoader::new()
        .view("layouts.app", "<main>@yield('body')</main>")
        .view(
            "components.card",
            "@props(title)<section {{ attributes.merge({ 'class': 'card' }) }}><h1>{{ title }}</h1>{{ slot }}</section>",
        )
        .view(
            "page",
            "@extends('layouts.app')@section('body')<x-card title=\"Items\" class=\"lead\"><ul>@foreach(row in rows)<li>{{ row.name }}:{{ row.rank }}</li>@endforeach</ul></x-card>@endsection",
        );

    let env = Environment::builder(loader).build();
    let row0: BTreeMap<&str, Value<'_>> = BTreeMap::from([
        ("name", Value::borrowed("City <0> & region")),
        ("rank", Value::Int(0)),
    ]);
    let row1: BTreeMap<&str, Value<'_>> = BTreeMap::from([
        ("name", Value::borrowed("Town \"1\"")),
        ("rank", Value::Int(1)),
    ]);
    let rows = vec![
        Value::Map(row0.into_iter().map(|(k, v)| (k.into(), v)).collect()),
        Value::Map(row1.into_iter().map(|(k, v)| (k.into(), v)).collect()),
    ];
    let mut data = ValueMap::new();
    data.insert("rows".into(), Value::List(rows));

    let html = env.render("page", data)?;
    assert_eq!(
        html,
        "<main><section class=\"card lead\"><h1>Items</h1><ul><li>City &lt;0&gt; &amp; region:0</li><li>Town &quot;1&quot;:1</li></ul></section></main>"
    );

    // Also verify zero-copy TemplateData + render_data without the `derive` feature.
    let mut map_data: BTreeMap<&str, &str> = BTreeMap::new();
    map_data.insert("greeting", "Hello <Rust>");
    let env2 = Environment::builder(MemoryLoader::new().view("hi", "{{ greeting }}")).build();
    assert_eq!(env2.render_data("hi", &map_data)?, "Hello &lt;Rust&gt;");
    let _ = map_data.to_template_value();
    Ok(())
}

#[test]
fn minimal_core_translations_nl2br_json_and_ranges() -> Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let en = dir.path().join("en");
    std::fs::create_dir_all(&en).expect("create en dir");
    std::fs::write(
        en.join("messages.json"),
        r#"{
            "greet": "Hello :Name (:NAME)!",
            "items": "{0} no items|{1} one item|[2,*] :count items"
        }"#,
    )
    .expect("write messages.json");
    let translator = JsonTranslator::load(dir.path(), "en")?;

    let loader = MemoryLoader::new().view(
        "misc",
        "{{ __('messages.greet', { 'name': 'world' }) }}|{{ trans_choice('messages.items', 3) }}|{{ nl2br(lines) }}|@json(nums)|@foreach(i in 1..=3){{ i }}@endforeach",
    );
    let env = Environment::builder(loader).translator(translator).build();

    let mut data = ValueMap::new();
    data.insert("lines".into(), Value::string("a<1>\nb\r\nc"));
    data.insert(
        "nums".into(),
        Value::List(vec![Value::Int(1), Value::Float(2.5)]),
    );

    let html = env.render("misc", data)?;
    assert_eq!(
        html,
        "Hello World (WORLD)!|3 items|a&lt;1&gt;<br />\nb<br />\r\nc|[1,2.5]|123"
    );
    let _ = Number::Int(0);
    Ok(())
}

#[test]
fn request_context_clone_host_state_preserves_host_fields_without_cloning_maps() -> Result<()> {
    use oxblade::engine::{Limits, RenderBudget, RequestContext};

    #[derive(Debug, PartialEq, Eq)]
    struct BudgetTag(&'static str);

    #[derive(Debug, PartialEq, Eq)]
    struct HostNote(&'static str);

    #[derive(Debug, PartialEq, Eq)]
    struct ExtraNote(&'static str);

    let budget =
        RenderBudget::new(Limits::default().with_work(100)).with_extension(BudgetTag("budget-ok"));

    // Clone from a short-lived borrowed RequestContext into a 'static RequestContext.
    let cloned_static: RequestContext<'static> = {
        let short_lived = String::from("ephemeral-user");
        let mut session = ValueMap::with_capacity(64);
        for i in 0..32 {
            session.insert(format!("k{i}"), Value::Int(i));
        }
        session.retain(|k, _| k == "k0");
        session.insert("borrowed".into(), Value::borrowed(&short_lived));
        let mut old_input = ValueMap::with_capacity(32);
        old_input.insert("email".into(), Value::string("a@example.test"));
        let mut context = ValueMap::with_capacity(32);
        context.insert("trace".into(), Value::string("t1"));
        let mut errors = ValueMap::with_capacity(32);
        errors.insert("default".into(), Value::Map(ValueMap::new()));
        let mut abilities = indexmap::IndexMap::with_capacity(32);
        abilities.insert("edit".into(), true);

        let original = RequestContext::new()
            .with_budget(budget.clone())
            .with_environment("staging")
            .with_locale("nl_BE")
            .with_session(session)
            .with_old_input(old_input)
            .with_context(context)
            .with_errors(errors)
            .with_user(Value::borrowed(&short_lived))
            .with_abilities(abilities)
            .with_context_attachment(HostNote("host-ok"));

        let cloned = original.clone_host_state();
        // Copy-on-write: adding an attachment to the clone must not mutate the original.
        let with_extra = cloned
            .clone()
            .with_context_attachment(ExtraNote("only-clone"));
        assert_eq!(
            original.context_attachment::<HostNote>(),
            Some(&HostNote("host-ok"))
        );
        assert_eq!(original.context_attachment::<ExtraNote>(), None);
        assert_eq!(
            with_extra.context_attachment::<HostNote>(),
            Some(&HostNote("host-ok"))
        );
        assert_eq!(
            with_extra.context_attachment::<ExtraNote>(),
            Some(&ExtraNote("only-clone"))
        );

        // Verify same-lifetime assignment also works seamlessly for wrapper functions.
        fn rewrap<'a>(request: &RequestContext<'a>) -> RequestContext<'a> {
            request.clone_host_state()
        }
        let same_life = rewrap(&original);
        assert_eq!(same_life.environment, "staging");
        assert_eq!(
            same_life.context_attachment::<HostNote>(),
            Some(&HostNote("host-ok"))
        );

        cloned
    };

    assert_eq!(cloned_static.environment, "staging");
    assert_eq!(cloned_static.locale.as_deref(), Some("nl_BE"));
    assert_eq!(
        cloned_static.extension::<BudgetTag>(),
        Some(&BudgetTag("budget-ok"))
    );
    assert_eq!(
        cloned_static.context_attachment::<HostNote>(),
        Some(&HostNote("host-ok"))
    );

    // Caller data maps and user are empty with zero preallocated capacity.
    assert!(cloned_static.session.is_empty());
    assert_eq!(cloned_static.session.capacity(), 0);
    assert!(cloned_static.old_input.is_empty());
    assert_eq!(cloned_static.old_input.capacity(), 0);
    assert!(cloned_static.context.is_empty());
    assert_eq!(cloned_static.context.capacity(), 0);
    assert!(cloned_static.errors.is_empty());
    assert_eq!(cloned_static.errors.capacity(), 0);
    assert!(cloned_static.abilities.is_empty());
    assert_eq!(cloned_static.abilities.capacity(), 0);
    assert!(cloned_static.user.is_none());

    // Verify preserved host attachment and shared budget work through an actual render.
    let loader = MemoryLoader::new().view("v", "@hostnote()");
    let env = Environment::builder(loader)
        .directive_fn("hostnote", |_, out, cx| {
            let note = cx
                .request()
                .context_attachment::<HostNote>()
                .map(|n| n.0)
                .unwrap_or("missing");
            out.escaped(note)
        })?
        .build();
    let before = budget.remaining_work();
    let html = env.render_layers("v", [], &cloned_static, None)?;
    assert_eq!(html, "host-ok");
    assert!(budget.remaining_work() < before);
    Ok(())
}

#[cfg(feature = "derive")]
mod derive_without_check {
    use oxblade::{
        Shape, Shared, TemplateData, View, engine::Environment, error::Result,
        extend::borrowed_receiver, loader::MemoryLoader, value::ValueMap,
    };
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, Shape, View, Shared, TemplateData)]
    #[view("v")]
    struct Item {
        label: String,
    }

    #[oxblade::methods]
    impl Item {
        pub fn shout(&self) -> String {
            self.label.to_uppercase()
        }
    }

    #[derive(Deserialize, Serialize, Shape)]
    struct Badge {
        text: String,
    }

    #[oxblade::component("mini-badge")]
    impl Badge {
        #[oxblade::expose]
        pub fn upper(&self) -> String {
            self.text.to_uppercase()
        }
    }

    #[test]
    fn derive_macros_compile_and_run_without_check_or_format() -> Result<()> {
        let loader = MemoryLoader::new()
            .view("components.mini-badge", "<span>{{ upper() }}</span>")
            .view("v", "{{ label }}")
            .view("page", "{{ item.shout() }}|<x-mini-badge text=\"ok\" />");
        let env = Environment::builder(loader)
            .components(oxblade::render::components::components())
            .methods(oxblade::render::components::methods())
            .build();
        let item = Item {
            label: "hello".into(),
        };
        let mut data = ValueMap::new();
        data.insert("item".into(), borrowed_receiver(&item));
        assert_eq!(env.render("page", data)?, "HELLO|<span>OK</span>");
        assert_eq!(env.render_data(Item::NAME, &item)?, "hello");
        fn assert_shared<T: Shared>() {}
        assert_shared::<Item>();
        assert!(matches!(
            <Item as Shape>::serialize_shape(&mut Default::default()),
            oxblade::shape::TypeDesc::Ref(_)
        ));
        Ok(())
    }
}
