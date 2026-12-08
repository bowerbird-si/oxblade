fn main() {
    oxblade::aot::Builder::new("templates/oxblade")
        .compile()
        .expect("compile oxblade benchmark templates");
}
