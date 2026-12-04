/// Returns the built-in oxblade source for a name in the `pagination` namespace.
///
/// The renderer can look for an application override before asking for this fallback.
pub fn builtin_view(name: &str) -> Option<&'static str> {
    macro_rules! source {
        ($name:literal) => {
            include_str!(concat!(
                "../../resources/views/pagination/",
                $name,
                ".blade.php"
            ))
        };
    }

    Some(match name {
        "tailwind" => source!("tailwind"),
        "simple-tailwind" => source!("simple-tailwind"),
        "bootstrap-5" => source!("bootstrap-5"),
        "simple-bootstrap-5" => source!("simple-bootstrap-5"),
        "bootstrap-4" => source!("bootstrap-4"),
        "simple-bootstrap-4" => source!("simple-bootstrap-4"),
        "default" | "bootstrap-3" => source!("default"),
        "simple-default" | "simple-bootstrap-3" => source!("simple-default"),
        "semantic-ui" => source!("semantic-ui"),
        _ => return None,
    })
}
