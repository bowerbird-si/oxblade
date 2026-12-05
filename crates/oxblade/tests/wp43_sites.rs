#![allow(missing_docs, clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use oxblade::{
    engine::Environment,
    error::Result,
    extend::{ComponentContext, Output, PrefixComponentRender, Site},
    loader::{Loader, MemoryLoader, Source, missing_view},
    region::{RegionState, Registration},
};

fn with_site<L: Loader>(loader: L) -> Environment<L> {
    Environment::builder(loader)
        .directive_fn("site_key", |_, out, cx| out.escaped(cx.site().key()))
        .unwrap()
        .build()
}

#[test]
fn sites_are_stable_across_renders_and_independent_environments() {
    let build = || {
        with_site(
            MemoryLoader::new()
                .view("page", "@site_key|@site_key")
                .view("caller", "@include('page')"),
        )
    };
    let env = build();
    let direct = env.render("page", Default::default()).unwrap();
    let (first, second) = direct.split_once('|').unwrap();
    assert_ne!(first, second);
    assert_eq!(direct, env.render("page", Default::default()).unwrap());
    // The include puts the same program in a different render-local file slot.
    assert_eq!(direct, env.render("caller", Default::default()).unwrap());
    assert_eq!(
        direct,
        build().render("caller", Default::default()).unwrap()
    );
}

#[test]
fn edited_sources_change_the_key_even_when_the_opener_does_not_move() {
    let env = with_site(MemoryLoader::new());
    let key = |source| {
        env.render_str(source, Default::default())
            .unwrap()
            .split('|')
            .nth(1)
            .unwrap()
            .to_owned()
    };
    let original = key("original |@site_key| tail");
    assert_ne!(original, key("longer prefix |@site_key| tail"));
    assert_ne!(original, key("original |@site_key| changed"));
}

#[test]
fn site_uses_compiled_byte_offsets_after_source_hooks() {
    let key = |prefix| {
        Environment::builder(MemoryLoader::new())
            .prepare_source(move |source| format!("{prefix}{source}"))
            .directive_fn("site_key", |_, out, cx| out.escaped(cx.site().key()))
            .unwrap()
            .build()
            .render_str("|@site_key", Default::default())
            .unwrap()
            .split_once('|')
            .unwrap()
            .1
            .to_owned()
    };
    // These prefixes have the same character count, but different byte lengths.
    assert_ne!(key("a"), key("é"));
}

#[test]
fn callback_kinds_share_the_same_opener_site() {
    let loader = || MemoryLoader::new().view("page", "é:@site_key()body!@endsite_key");
    let eager = Environment::builder(loader())
        .block_directive_fn("site_key", "endsite_key", |_, body, out, cx| {
            out.escaped(cx.site().key())?;
            out.raw(body.as_str())
        })
        .unwrap()
        .build();
    let lazy = Environment::builder(loader())
        .block_directive_fn_lazy("site_key", "endsite_key", |_, body, out, cx| {
            out.escaped(cx.site().key())?;
            out.raw(body.render()?.as_str())
        })
        .unwrap()
        .build();
    let inline = with_site(loader());
    let eager = eager.render("page", Default::default()).unwrap();
    assert_eq!(eager, lazy.render("page", Default::default()).unwrap());
    assert_eq!(
        eager,
        inline
            .render("page", Default::default())
            .unwrap()
            .strip_suffix("@endsite_key")
            .unwrap()
    );
}

#[test]
fn view_identity_uses_loader_name_not_diagnostic_path_or_caller() {
    struct Aliases;

    impl Loader for Aliases {
        fn load(&self, name: &str) -> Result<Source> {
            let text = match name {
                "page" => "@include('partial')|<x-aliased-box />|<x-box />",
                "partial" | "components.box" | "/deploy/views/template.blade.html" => "@site_key",
                _ => return Err(missing_view(name)),
            };
            // Both aliases share the same diagnostic name and exact source.
            Ok(Source::new("/deploy/views/template.blade.html", text))
        }
    }

    let env = Environment::builder(Aliases)
        .alias_component("components.box", "aliased-box")
        .directive_fn("site_key", |_, out, cx| out.escaped(cx.site().key()))
        .unwrap()
        .build();
    let include = env.render("partial", Default::default()).unwrap();
    let component = env.render("components.box", Default::default()).unwrap();
    let diagnostic = env
        .render("/deploy/views/template.blade.html", Default::default())
        .unwrap();
    // Anonymous lookup exposes only the diagnostic path, unlike explicit aliases.
    assert_ne!(include, component);
    assert_ne!(component, diagnostic);
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        format!("{include}|{component}|{diagnostic}")
    );
}

#[test]
fn standalone_region_keeps_the_owning_view_site() {
    let selection = Arc::new(Mutex::new(None));
    let saved = Arc::clone(&selection);
    let seen = Arc::new(Mutex::new(Vec::<Site>::new()));
    let recorded = Arc::clone(&seen);
    let env = Environment::builder(
        MemoryLoader::new().view("page", "<main>@part()@site_key()@endpart</main>"),
    )
    .region_view("page")
    .region_fn(
        "part",
        "endpart",
        Registration::new("fixture.site", "1"),
        move |region| {
            if let Some(selection) = region.selection() {
                *saved.lock().unwrap() = Some(selection.clone());
            }
            let body = region.render_body(Default::default(), |_| Ok(()))?;
            region.out().write_body(body)
        },
    )
    .unwrap()
    .directive_fn("site_key", move |_, _, cx| {
        recorded.lock().unwrap().push(cx.site());
        Ok(())
    })
    .unwrap()
    .build();
    assert_eq!(
        env.render("page", Default::default()).unwrap(),
        "<main></main>"
    );
    let selection = selection.lock().unwrap().take().unwrap();
    assert!(
        env.render_region(&selection, &RegionState::default(), &Default::default())
            .unwrap()
            .is_empty()
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], seen[1]);
}

fn with_component_sites(loader: MemoryLoader) -> Environment<MemoryLoader> {
    Environment::builder(loader)
        .tag_namespace("wire", "fixture")
        .unwrap()
        .component_prefix("fixture", |_, _, cx, out| {
            out.escaped(cx.site().as_ref().map_or("no tag", Site::key))?;
            Ok(PrefixComponentRender::Direct)
        })
        .directive_fn("site_key", |_, out, cx| out.escaped(cx.site().key()))
        .unwrap()
        .build()
}

#[test]
fn component_sites_distinguish_tags_directives_and_source_revisions() {
    let source = "<wire:item />|<x-fixture-item />|@site_key";
    let build = |source| {
        with_component_sites(
            MemoryLoader::new()
                .view("page", source)
                .view("caller", "@include('page')"),
        )
    };
    let env = build(source);
    let render = |env: &Environment<_>, view| env.render(view, Default::default()).unwrap();
    let original = render(&env, "page");
    let keys: Vec<_> = original.split('|').collect();
    assert_eq!(keys.len(), 3);
    assert!(keys.iter().all(|key| key.len() == 64));
    assert_ne!(keys[0], keys[1]);
    assert_ne!(keys[0], keys[2]);
    assert_ne!(keys[1], keys[2]);
    assert_eq!(original, render(&env, "page"));
    assert_eq!(original, render(&build(source), "caller"));

    let edited = render(
        &build("<b/><wire:item />|<x-fixture-item />|@site_key"),
        "page",
    );
    assert_ne!(
        keys[0],
        edited
            .strip_prefix("<b/>")
            .unwrap()
            .split('|')
            .next()
            .unwrap()
    );
    assert_eq!(
        env.render_component("fixture-item", Default::default())
            .unwrap(),
        "no tag"
    );
}

#[test]
fn dynamic_components_use_their_own_tag_openers() {
    let env = with_component_sites(MemoryLoader::new().view(
        "page",
        r#"<x-dynamic-component component="fixture-item" />|<x-dynamic-component component="fixture-item" />"#,
    ));
    let render = || env.render("page", Default::default()).unwrap();
    let original = render();
    let (first, second) = original.split_once('|').unwrap();
    assert_eq!(first.len(), 64);
    assert_eq!(second.len(), 64);
    assert_ne!(first, second);
    assert_eq!(original, render());
}

#[derive(serde::Deserialize, oxblade::Shape)]
struct SiteComponent {
    #[serde(default)]
    tagless: String,
}

#[derive(serde::Serialize)]
struct SiteView {
    opener: String,
}

#[oxblade::component("site-component")]
impl SiteComponent {
    fn view(&self, cx: &ComponentContext<'_, '_>) -> SiteView {
        SiteView {
            opener: cx
                .site()
                .as_ref()
                .map_or(self.tagless.as_str(), Site::key)
                .to_owned(),
        }
    }

    fn render(&self, cx: &ComponentContext<'_, '_>, out: &mut Output) -> Result<()> {
        let site = cx.site();
        let key = site.as_ref().map_or(self.tagless.as_str(), Site::key);
        assert_eq!(cx.data()["opener"].display()?, key);
        out.escaped(key)
    }
}

#[test]
fn class_components_and_aliases_use_the_caller_tag_when_present() {
    let env = Environment::builder(
        MemoryLoader::new().view("page", "<x-site-component></x-site-component>|<x-alias />"),
    )
    .component(SiteComponent::OXBLADE_COMPONENT)
    .alias_component("site-component", "alias")
    .build();
    let render = || env.render("page", Default::default()).unwrap();
    let output = render();
    let (direct, alias) = output.split_once('|').unwrap();
    assert_eq!(direct.len(), 64);
    assert_eq!(alias.len(), 64);
    assert_ne!(direct, alias);
    assert_eq!(output, render());
    assert_eq!(
        env.render_component(
            "alias",
            [("tagless".into(), oxblade::value::Value::string("no tag"))]
                .into_iter()
                .collect(),
        )
        .unwrap(),
        "no tag"
    );
}
