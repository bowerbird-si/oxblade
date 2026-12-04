//! A reading list rendered with Blade in Laravel for Rust.

use std::process::ExitCode;

use laravel::{
    Application, crypt::Encrypter, foundation::ApplicationBuilder, http::Request, view::View,
};
use oxblade_laravel::{BladeEngine, BladeServiceProvider, routes, view};
use serde::Serialize;

const BASE_PATH: &str = env!("CARGO_MANIFEST_DIR");

fn main() -> ExitCode {
    configure(Application::configure()).run()
}

fn configure(builder: ApplicationBuilder) -> ApplicationBuilder {
    builder
        .with_env("APP_BASE_PATH", BASE_PATH)
        .with_config(|config, _| {
            let cipher = config.app.cipher;
            config
                .app
                .key
                .get_or_insert_with(|| Encrypter::generate_key(cipher));
        })
        .with_providers(|providers| {
            providers.add(BladeServiceProvider::new(|_| {
                BladeEngine::new().routes(routes! {
                    "books.index" => index,
                    "books.empty" => empty,
                    "books.preview" => preview,
                })
            }));
        })
        .with_routing(|routing, _| {
            routing.web(|routes| {
                routes.get("/", index);
                routes.get("/empty", empty);
                routes.post("/preview", preview);
            });
        })
}

#[derive(Serialize, oxblade::Shape, oxblade::View)]
#[view("books")]
struct Books {
    titles: Vec<String>,
}

async fn index() -> laravel::Result<View> {
    view(Books {
        titles: vec!["Middlemarch".into(), "Pride & Prejudice".into()],
    })
}

async fn empty() -> laravel::Result<View> {
    view(Books { titles: vec![] })
}

#[laravel::input]
struct Preview {
    title: String,
}

async fn preview(request: Request) -> laravel::Result<View> {
    let Preview { title } = request.parse()?;
    view(Books {
        titles: vec![title],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use laravel::testing::{MakesConsoleRequests, MakesHttpRequests};

    #[tokio::test]
    async fn renders_the_reading_list_and_book_preview() {
        let app = configure(Application::configure().for_testing(BASE_PATH)).create();

        let index = app.get("/").await;
        index
            .assert_ok()
            .assert_see_html("<title>Reading list</title>")
            .assert_see_html("<meta name=\"description\" content=\"A sample reading list\">")
            .assert_see_html("<h1>Your reading list</h1>")
            .assert_see_html("<li>Middlemarch</li>")
            .assert_see_html("<li>Pride &amp; Prejudice</li>")
            .assert_see_html("<p>2 books</p>")
            .assert_see_html("<footer><a href=\"/\">Show the sample list</a>")
            .assert_see_html("<a href=\"/empty\">Show an empty list</a>")
            .assert_see_html("<form method=\"POST\" action=\"/preview\">");

        let Some(token) = index.session("_token").and_then(|value| value.as_str()) else {
            panic!("the web route should start a session with a CSRF token");
        };
        index.assert_see_html(&format!(
            r#"<input type="hidden" name="_token" value="{token}""#
        ));

        app.get("/empty")
            .await
            .assert_ok()
            .assert_see_html("<li>No books yet.</li>")
            .assert_see_html("<p>0 books</p>");

        app.post("/preview")
            .with_cookies_from(&index)
            .form([("_token", token), ("title", "A <Book>")])
            .await
            .assert_ok()
            .assert_see_html("<li>A &lt;Book&gt;</li>")
            .assert_see_html("<p>1 book</p>");
    }

    #[tokio::test]
    async fn checks_every_blade_template() {
        let app = configure(Application::configure().for_testing(BASE_PATH)).create();

        app.command("blade:check")
            .await
            .assert_successful()
            .assert_output_contains("Checked 3 Blade templates");
    }
}
