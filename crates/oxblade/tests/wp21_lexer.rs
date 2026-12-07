#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)] // Test, bench and example code may unwrap.
use oxblade::{
    ast::DirectiveName,
    error::ErrorKind,
    lexer::{DirectiveTable, Mode, TokenKind, lex},
    parser::parse,
    span::FileId,
};

#[test]
fn suffix_lookup_preserves_arguments_and_diagnostics_after_recovery() {
    let source = format!("@json ( @json({} @json(/* ) */ [')'])", " ".repeat(200));
    let file = FileId(3);
    let table = DirectiveTable::new();
    for mode in [Mode::Template, Mode::Lossless] {
        let lexed = lex(file, &source, &table, mode);
        let token = lexed.tokens.last().unwrap();
        let TokenKind::Directive(DirectiveName::Json, Some(args)) = token.kind else {
            panic!("expected a recovered @json directive, got {token:?}");
        };
        assert_eq!(args.slice(&source), Some("/* ) */ [')']"));
        assert_eq!(args.file, file);
        assert_eq!(lexed.errors.len(), 2);
    }

    let parsed = parse(file, &source, &table);
    let offsets: Vec<_> = parsed
        .errors
        .iter()
        .map(|error| {
            assert_eq!(error.kind, ErrorKind::Lex);
            assert_eq!(error.message, "unclosed directive arguments");
            error.span.unwrap().start
        })
        .collect();
    assert_eq!(offsets, [6, 13]);
}

#[test]
fn blade_comments_are_stripped_before_tags_and_directives_in_template_mode() {
    use oxblade::{
        engine::{Environment, Limits, Options, RequestContext},
        loader::MemoryLoader,
        value::ValueMap,
    };

    let env = Environment::builder(
        MemoryLoader::new()
            .view("components.ab", "<span>{{ title }}</span>")
            .view(
                "page",
                concat!(
                    "x{{-- hidden --}}@csrf\n",
                    "a{{-- hidden --}}@unless(true)NOb{{-- hidden --}}@endunless\n",
                    "@i{{-- hidden --}}f(true)OK @end{{-- hidden --}}if\n",
                    "@{{-- hidden --}}@csrf\n",
                    "@@i{{-- hidden --}}f (true)\n",
                    "@{{-- hidden --}}{{ x }}\n",
                    "<x-{{--name--}}ab title=\"x@if\" />\n",
                    "<x-ab title=\"{{\u{200b}1\u{200b}}}\" />\n",
                    "<x-ab title=\"{{\u{feff}2\u{feff}}}\" />\n",
                ),
            ),
    )
    .options(Options {
        limits: Limits::default(),
        ..Options::default()
    })
    .build();

    let rendered = env
        .render_layers("page", [ValueMap::new()], &RequestContext::default(), None)
        .unwrap();
    assert_eq!(
        rendered,
        concat!(
            "x@csrf\n",
            "a@unless(true)NOb@endunless\n",
            "OK @csrf\n",
            "@if(true)\n",
            "{{ x }}\n",
            "<span>x@if</span><span>1</span><span>2</span>"
        )
    );

    // Custom block directives split or preceded by comments follow the same phase order.
    let mut table = DirectiveTable::new();
    table.register_directive("spaceless", true);
    table.register_directive("endspaceless", true);
    let literal = lex(
        FileId(0),
        "a{{-- hidden --}}@spaceless<p> </p>b{{-- hidden --}}@endspaceless",
        &table,
        Mode::Template,
    );
    assert!(
        !literal
            .tokens
            .iter()
            .any(|token| matches!(token.kind, TokenKind::Directive(..))),
        "{:?}",
        literal.tokens
    );

    for source in [
        "@space{{-- hidden --}}less<p> </p>@endspaceless",
        "@spaceless<p> </p>@end{{-- hidden --}}spaceless",
    ] {
        let lexed = lex(FileId(0), source, &table, Mode::Template);
        let directives: Vec<_> = lexed
            .tokens
            .iter()
            .filter_map(|token| match &token.kind {
                TokenKind::Directive(name, _) => Some(name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            directives,
            [
                DirectiveName::Custom("spaceless".into()),
                DirectiveName::Custom("endspaceless".into()),
            ],
            "{source}"
        );
    }

    let escaped = lex(
        FileId(0),
        "@{{-- hidden --}}@spaceless<p> </p>@endspaceless",
        &table,
        Mode::Template,
    );
    assert!(
        escaped
            .tokens
            .iter()
            .any(|token| matches!(token.kind, TokenKind::Escaped { .. })),
        "{:?}",
        escaped.tokens
    );

    // Diagnostic spans after multibyte UTF-8 and comments stay valid UTF-8 ranges in original source.
    let bad = "é{{-- 漢 --}}@if(1 + ) @endif";
    let parsed = parse(FileId(0), bad, &DirectiveTable::new());
    assert!(!parsed.errors.is_empty());
    for error in &parsed.errors {
        let span = error.span.expect("diagnostic has span");
        assert!(
            span.slice(bad).is_some(),
            "span {span:?} must slice original UTF-8 source"
        );
    }

    // Lossless mode keeps original token boundaries and does not strip comments before lexing.
    let lossless_src = "x{{-- hidden --}}@csrf\n";
    let lossless = lex(
        FileId(0),
        lossless_src,
        &DirectiveTable::new(),
        Mode::Lossless,
    );
    let reconstructed: String = lossless
        .tokens
        .iter()
        .map(|token| token.span.slice(lossless_src).unwrap())
        .collect();
    assert_eq!(reconstructed, lossless_src);
}
