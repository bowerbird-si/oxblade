//! The lexer and the template parser never panic, and token spans partition the source.

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxblade::{
    lexer::{self, DirectiveTable, Mode},
    parser,
    span::FileId,
};

fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    let plain = DirectiveTable::new();
    let mut custom = DirectiveTable::new();
    custom.register_directive("custom", false);
    custom.register_directive("line", true);
    custom.register_condition("admin");
    for table in [&plain, &custom] {
        for mode in [Mode::Template, Mode::Lossless] {
            let lexed = lexer::lex(FileId(0), source, table, mode);
            let mut offset = 0u32;
            for token in &lexed.tokens {
                assert_eq!(token.span.start, offset, "tokens must be contiguous");
                assert!(token.span.end >= token.span.start);
                assert!(source.is_char_boundary(token.span.end as usize));
                offset = token.span.end;
            }
            if !lexed.tokens.is_empty() {
                assert_eq!(
                    offset as usize,
                    source.len(),
                    "tokens must cover the source"
                );
            }
        }
        let parsed = parser::parse(FileId(0), source, table);
        for error in &parsed.errors {
            if let Some(span) = error.span {
                assert!(span.start <= span.end);
            }
        }
    }
});
