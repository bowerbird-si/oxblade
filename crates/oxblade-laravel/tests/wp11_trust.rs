#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use laravel::Application;
use laravel::testing::MakesHttpRequests;
use laravel::view::{Engine, Html, Template, View};
use oxblade_laravel::{Abilities, TRUST_KEY, TrustedNodes, prepare_view, view};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("probe::page")]
struct Page {
    posts: Vec<Post>,
    abilities: Abilities,
    plain: Value,
    #[serde(rename = "a/b~c")]
    escaped_key: Option<oxblade::Html>,
    variant: Content,
}

#[derive(Serialize, oxblade::Shape)]
struct Post {
    body: oxblade::Html,
}

#[derive(Serialize, oxblade::Shape)]
enum Content {
    Wrapped(oxblade::Html, String),
}

fn page(heading: &str) -> Page {
    Page {
        abilities: Abilities::default(),
        posts: [heading, "<i>second</i>"]
            .map(|body| Post {
                body: oxblade::Html::new(body),
            })
            .into(),
        plain: json!({"__oxblade_html": heading, "copy": heading}),
        escaped_key: Some(oxblade::Html::new("<p>escaped key</p>")),
        variant: Content::Wrapped(oxblade::Html::new("<b>enum</b>"), "<b>enum</b>".to_owned()),
    }
}

struct TrustProbe;

impl Engine for TrustProbe {
    fn render(&self, template: &Template<'_>) -> laravel::Result<Html> {
        let layers = template.data_layers();
        let trusted = TrustedNodes::from_layers(layers);
        let posts = layers.view["posts"].as_array().unwrap();
        let body = &posts[0]["body"];
        assert!(!trusted.contains(&body.clone()));
        assert!(!trusted.contains(&layers.view["plain"]["copy"]));
        assert!(trusted.contains(&layers.view["a/b~c"]));
        assert!(trusted.contains(&layers.view["variant"]["Wrapped"][0]));
        assert!(!trusted.contains(&layers.view["variant"]["Wrapped"][1]));
        assert!(!layers.view.contains_key(TRUST_KEY));

        // The framework layers are borrowed. Sorting reference nodes preserves their identity.
        let mut refs: Vec<_> = posts.iter().map(|post| &post["body"]).collect();
        refs.reverse();
        assert_eq!(
            trusted.contains(refs[0]),
            trusted.contains(&posts[1]["body"])
        );

        // Exercise the final-value check against a replacement at the original paths.
        let mut reordered = layers.view.clone();
        let mut final_layers = layers;
        reordered
            .get_mut("posts")
            .unwrap()
            .as_array_mut()
            .unwrap()
            .reverse();
        final_layers.view = &reordered;
        let reordered_trust = TrustedNodes::from_layers(final_layers);
        assert!(
            reordered["posts"]
                .as_array()
                .unwrap()
                .iter()
                .all(|post| !reordered_trust.contains(&post["body"]))
        );

        // Shared data is lower priority than view data. It cannot inherit trust if the view
        // field disappears, even when the shared value has identical bytes.
        let mut missing = layers.view.clone();
        missing.shift_remove("posts");
        final_layers.view = &missing;
        let shared = TrustedNodes::from_layers(final_layers);
        assert!(!shared.contains(&layers.shared["posts"][0]["body"]));

        Ok(Html::raw(format!(
            "{} {}",
            trusted.contains(body),
            body.as_str().unwrap()
        )))
    }
}

fn app() -> Application {
    Application::configure()
        .with_views(|views, _| {
            views
                .engine("blade.html", TrustProbe)
                .namespace("probe", laravel::embed!("tests/wp11_views"))
                .share("posts", json!([{"body": "<b>first</b>"}]));
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.get("/view", || async { view(page("<b>request</b>")) });
            });
        })
        .create()
}

#[tokio::test]
async fn provenance_travels_with_the_view_and_the_framework_assertion_sees_plain_data() {
    let app = app();
    let first = view(page("<b>first</b>")).unwrap();
    let second = view(page("<b>second</b>")).unwrap();
    let clone: View = first.clone();
    app.scope(async || {
        assert_eq!(second.render().unwrap().as_str(), "true <b>second</b>");
        assert_eq!(first.render().unwrap().as_str(), "true <b>first</b>");
        assert_eq!(clone.render().unwrap().as_str(), "true <b>first</b>");

        let changed = prepare_view(page("<b>first</b>"))
            .unwrap()
            .with(
                "posts",
                json!([{"body": "<b>first</b>"}, {"body": "<i>second</i>"}]),
            )
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(changed.render().unwrap().as_str(), "false <b>first</b>");

        let marked_up = first.with_html("posts", Html::raw("instead of the list"));
        assert_eq!(marked_up.render().unwrap().as_str(), "false <b>first</b>");
    })
    .await;

    app.get("/view")
        .await
        .assert_ok()
        .assert_view_is("probe::page")
        .assert_view_has("posts.0.body", "<b>request</b>")
        .assert_view_has("abilities", json!({}))
        .assert_see_html("true <b>request</b>");
}

fn json_at_depth(depth: usize, maps: bool) -> Value {
    (0..depth).fold(json!(true), |child, _| {
        if maps {
            Value::Object(serde_json::Map::from_iter([("child".into(), child)]))
        } else {
            Value::Array(vec![child])
        }
    })
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("depth")]
struct DepthModel {
    value: Value,
}

#[test]
fn typed_preparation_and_overrides_reject_excessive_json_depth() {
    use oxblade::error::{Error, ErrorKind};

    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for maps in [false, true] {
                let model = DepthModel {
                    value: json_at_depth(100_000, maps),
                };
                let prepared = prepare_view(&model);
                let overridden = prepare_view(DepthModel { value: Value::Null })
                    .unwrap()
                    .with("value", &model.value);
                let mut value = model.value;
                loop {
                    value = match value {
                        Value::Array(mut values) => values.pop().unwrap(),
                        Value::Object(mut fields) => fields.remove("child").unwrap(),
                        _ => break,
                    };
                }
                for result in [prepared, overridden] {
                    let error = result.err().expect("expected the depth limit");
                    assert_eq!(
                        error.downcast_ref::<Error>().unwrap().kind,
                        ErrorKind::Limit
                    );
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[tokio::test]
async fn prepared_models_and_overrides_render_hundred_container_values_unchanged() {
    use oxblade_laravel::{BladeEngine, BladeServiceProvider};
    use std::fs;

    let root = tempfile::tempdir().unwrap();
    let views = root.path().join("resources/views");
    fs::create_dir_all(&views).unwrap();
    fs::write(views.join("depth.blade.html"), "@json(value)").unwrap();
    let app = Application::configure()
        .for_testing(root.path())
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    app.scope(async || {
        for maps in [false, true] {
            let value = json_at_depth(100, maps);
            let expected = value.to_string();
            let prepared = view(DepthModel {
                value: value.clone(),
            })
            .unwrap();
            let overridden = prepare_view(DepthModel { value: Value::Null })
                .unwrap()
                .with("value", value)
                .unwrap()
                .build()
                .unwrap();
            for view in [prepared, overridden] {
                assert_eq!(view.render().unwrap().as_str(), expected);
            }
        }
    })
    .await;
}
