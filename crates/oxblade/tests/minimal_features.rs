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
