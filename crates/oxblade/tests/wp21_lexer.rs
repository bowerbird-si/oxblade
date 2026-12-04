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
