//! Build script compiling dual-mode Blade conformance templates ahead of time.

fn main() {
    if let Err(err) = oxblade::aot::Builder::new("views").compile() {
        panic!("oxblade::aot compilation failed: {err}");
    }
}
