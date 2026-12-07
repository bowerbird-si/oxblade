#![allow(missing_docs, clippy::unwrap_used)]

#[path = "../../../conformance/markdown/check.rs"]
mod corpus;

#[test]
fn mail_markdown_matches_laravel_differential() {
    corpus::check("mail", oxblade_mail::parse_markdown);
}
