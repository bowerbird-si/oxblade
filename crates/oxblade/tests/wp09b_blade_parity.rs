#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use std::sync::Arc;

use oxblade::{
    engine::{Environment, RequestContext},
    error::{ErrorKind, Result},
    loader::{Loader, Source, missing_view},
    value::{Value, ValueMap},
};

struct Views<'a>(&'a [(&'a str, &'a str)]);

impl Loader for Views<'_> {
    fn load(&self, name: &str) -> Result<Source> {
        self.0
            .iter()
            .find(|(view, _)| *view == name)
            .map(|(_, text)| Source::new(name, *text))
            .ok_or_else(|| missing_view(name))
    }
}

fn render(template: &str) -> Result<String> {
    let views = [("view", template), ("layout", "<main>layout</main>")];
    Environment::builder(Views(&views))
        .build()
        .render("view", ValueMap::new())
}

#[test]
fn layout_footer_newline_depends_on_the_compiled_tail() {
    for (tail, expected) in [
        ("", "A|\n"),
        ("@if(true)B @endif{{-- hidden --}}", "A|B "),
        ("@if(true)B @endif\r", "A|B "),
        ("@if(true)B @endif\r\n", "A|B \n"),
        ("@if(true)B @endif ", "A|B  \n"),
        ("{{ 'B' }}", "A|B"),
        ("{{ 'B' }}\r", "A|B"),
        ("{{ 'B' }}\r\n", "A|B\r\n\n"),
    ] {
        let template = format!("@extends('layout')A|{tail}");
        assert_eq!(
            render(&template).unwrap(),
            format!("{expected}<main>layout</main>"),
            "{tail:?}"
        );
    }
}

#[test]
fn escaped_directive_arguments_are_visible_to_the_echo_pass() {
    assert_eq!(
        render("A|@@unknown (@{{ client }}{{ 'server' }})").unwrap(),
        "A|@unknown({{ client }}server)"
    );
}

#[test]
fn statement_discovery_and_replacement_use_distinct_offsets() {
    for (template, expected) in [
        ("a@if(false)bad|a@@if(false)|@endif B", "a B"),
        (
            "a@if(false)x|@unknown|a@@if(false)y|@endif Z",
            "a@if(false)x|@unknown|a@ Z",
        ),
    ] {
        assert_eq!(render(template).unwrap(), expected);
    }
}

#[test]
fn registered_names_are_case_sensitive_and_builtin_names_are_not() {
    let views = [(
        "view",
        "@MONEY(2)|@Money(2)|@Weekend()<b>open</b>@elseWeekend closed @endWeekend|@WEEKEND()|@IF(true)<b>yes</b>@ENDIF",
    )];
    let engine = Environment::builder(Views(&views))
        .helper("Money", Arc::new(|_| Ok(Value::string("price"))))
        .directive_helper("Money", false)
        .unwrap()
        .helper("Weekend", Arc::new(|_| Ok(Value::Bool(true))))
        .condition_helper("Weekend")
        .unwrap()
        .build();
    assert_eq!(
        engine.render("view", ValueMap::new()).unwrap(),
        "@MONEY(2)|price|<b>open</b>|@WEEKEND()|<b>yes</b>"
    );
}

#[test]
fn switch_prefix_rejects_bare_unicode_space_but_accepts_it_in_a_comment() {
    let error = render("A|@switch(1)\u{a0}@case(1) yes @break @endswitch").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Parse);
    assert_eq!(
        render("A|@switch(1) /*\u{a0}*/ @case(1) yes @break @endswitch").unwrap(),
        "A| yes "
    );
}

#[test]
fn form_directives_and_csrf_field_encode_attribute_values() {
    let views = [("view", "@csrf|{{ csrf_field() }}|@method('P<&\"')")];
    let engine = Environment::builder(Views(&views)).build();
    let request = RequestContext {
        session: ValueMap::from([("_token".into(), Value::string("t<&\""))]),
        ..RequestContext::default()
    };
    let field =
        r#"<input type="hidden" name="_token" value="t&lt;&amp;&quot;" autocomplete="off">"#;
    let method = r#"<input type="hidden" name="_method" value="P&lt;&amp;&quot;">"#;
    assert_eq!(
        engine.render_layers("view", [], &request, None).unwrap(),
        format!("{field}|{field}|{method}")
    );
}
