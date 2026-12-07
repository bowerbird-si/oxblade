#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::{fs, path::Path};

use laravel::{Application, view::view};
use oxblade_laravel::{
    BladeEngine, BladeServiceProvider,
    translation::{TranslationConfig, set_locale},
};

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[tokio::test]
async fn adapter_uses_configured_fallback_and_request_locale_without_leaking_it() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/home.blade.html",
        "{{ __('Welcome') }}|{{ trans('messages.fallback') }}|@choice('messages.qty', 1.5)|{{ __('pagination.previous') }}|{{ __('pagination.next') }}",
    );
    write(
        root.path(),
        "lang/en.json",
        r#"{"Welcome":"<b>Welcome</b>"}"#,
    );
    write(root.path(), "lang/nl.json", r#"{"Welcome":"Welkom"}"#);
    write(
        root.path(),
        "lang/nl/messages.json",
        r#"{"qty":"{1.5} <b>:count</b>|other"}"#,
    );
    write(
        root.path(),
        "lang/fr/messages.json",
        r#"{"fallback":"français","qty":"{1.5} :count FR|other"}"#,
    );
    write(
        root.path(),
        "lang/nl/pagination.json",
        r#"{"previous":"<b>Vorige</b>"}"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_env("APP_LOCALE", "en")
        .with_env("APP_FALLBACK_LOCALE", "fr")
        .with_config(|config, env| {
            config.set(TranslationConfig::from_env(env));
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    let render = || view("home", ()).render().unwrap().into_string();
    let dutch = app.scope(async || {
        set_locale("nl").unwrap();
        render()
    });
    let english = app.scope(async || render());
    let (dutch, english) = tokio::join!(dutch, english);
    assert_eq!(
        dutch,
        "Welkom|français|<b>1.5</b>|&lt;b&gt;Vorige&lt;/b&gt;|Next &raquo;"
    );
    assert_eq!(
        english,
        "&lt;b&gt;Welcome&lt;/b&gt;|français|1.5 FR|&laquo; Previous|Next &raquo;"
    );
    assert_eq!(app.scope(async || render()).await, english);
}

#[tokio::test]
async fn adapter_forwards_structured_translation_groups_and_keeps_pagination_defaults() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        "resources/views/editor.blade.html",
        "@foreach((k, v) in trans('editor', {'name': 'ada'})){{ k }}={{ v }};@endforeach|{{ __('pagination.previous') }}",
    );
    write(
        root.path(),
        "lang/en/editor.json",
        r#"{"title":"Editor :name","save":"Save"}"#,
    );

    let app = Application::configure()
        .for_testing(root.path())
        .with_env("APP_LOCALE", "en")
        .with_env("APP_FALLBACK_LOCALE", "en")
        .with_config(|config, env| {
            config.set(TranslationConfig::from_env(env));
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| BladeEngine::new()));
        })
        .create();
    let rendered = app
        .scope(async || view("editor", ()).render().unwrap().into_string())
        .await;
    assert_eq!(rendered, "title=Editor ada;save=Save;|&laquo; Previous");
}
