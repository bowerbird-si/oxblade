#![allow(missing_docs, clippy::unwrap_used)] // Test code may unwrap.

use std::{fs, path::Path};

const ENGINE: &str = "engine.rs";
const PAGINATION: &str = "pagination/integration.rs";

// Inventory the adapter's direct view-data boundaries. A new boundary must
// either forward caller data unchanged or use the core adapter-variable API.
const BOUNDARIES: &[(&str, &str, usize)] = &[
    (ENGINE, "ValueMap::", 2),
    (ENGINE, "collect::<ValueMap", 2),
    (PAGINATION, "ValueMap::", 1),
    (PAGINATION, ".render_links(", 1),
    (ENGINE, ".render_section_layers(", 1),
    (ENGINE, ".render_fragment_layers(", 1),
    (ENGINE, ".render_each_layers(", 1),
    (ENGINE, ".render_layers(", 1),
    (ENGINE, ".render_layers_without_bound_region_selections(", 1),
    (ENGINE, ".with_html(", 1), // Reserved mail transport marker, not a local.
    ("trust.rs", ".with_html(", 1), // Reserved provenance marker, not a local.
    ("views.rs", ".with_html(", 2), // Caller-chosen name and reserved operation marker.
    ("views.rs", ".with(", 3),  // Thread-local operation input, not a view binding.
    ("nested.rs", ".with(", 3), // Thread-local nested render state.
    ("recipe.rs", ".with(", 4), // Thread-local replay state.
    ("warming.rs", ".with(", 3), // Thread-local warm-up state.
    ("views.rs", "laravel::view::view(", 3), // Caller-supplied data or empty views.
    ("trust.rs", "laravel::view::view(", 1), // Caller-supplied data.
];

fn compact(source: &str) -> String {
    source.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn consumes_only(mut source: &str, name: &str, allowed: &[&str]) -> bool {
    while let Some(at) = source.find(name) {
        let after = &source[at..];
        if let Some(prefix) = allowed
            .iter()
            .find(|candidate| after.starts_with(**candidate))
        {
            source = &after[prefix.len()..];
        } else {
            return false;
        }
    }
    true
}

fn valid_pagination(source: &str) -> bool {
    let source = compact(source);
    // Anything mutating the data passed to render_links is either caller
    // passthrough or a typed AdapterVariable::Variant.bind site.
    let mut verified = source
        .replace("letmutfields=ValueMap::new();", "")
        .replace("fields.insert(key.display()?,value);", "")
        .replace(
            ".render_links(&name,fields)",
            ".render_links(&name,verified)",
        );
    while let Some(at) = verified.find("AdapterVariable::") {
        let start = at + "AdapterVariable::".len();
        let symbol = verified[start..]
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            .count();
        let call = start + symbol;
        const BIND: &str = ".bind(&mutfields,";
        if symbol == 0 || !verified[call..].starts_with(BIND) {
            return false;
        }
        verified.replace_range(at..call + BIND.len(), "verified(");
    }
    !verified.contains("fields")
}

fn valid_engine(source: &str) -> bool {
    let source = compact(source);
    // Mail defaults must be constructed by a typed layer. The only other
    // uses of these bindings are the existing caller data pass-throughs.
    if !consumes_only(
        &source,
        "mail_defaults",
        &[
            "mail_defaults=oxblade::implicit::AdapterVariable::layer([",
            "mail_defaults=ValueMap::new();",
            "mail_defaults).chain(layers).chain([markup]);",
        ],
    ) {
        return false;
    }
    for (boundary, call) in [
        (
            ".render_section_layers(",
            ".render_section_layers(name,layers,&request)",
        ),
        (
            ".render_fragment_layers(",
            ".render_fragment_layers(name,layers,&request,names.as_deref())",
        ),
        (
            ".render_each_layers(",
            ".render_each_layers(name,Value::Json(items),binding,None,layers,&request)",
        ),
        (
            ".render_layers(",
            ".render_layers(name,layers,&request,block)",
        ),
        (".with_html(", ".with_html(TEXT_MAIL,Html::raw(\"\"))"),
    ] {
        if !consumes_only(&source, boundary, &[call]) {
            return false;
        }
    }
    let Some((_, request_layers)) = source.split_once("letlayers=[source_layers.shared,") else {
        return false;
    };
    let Some((request_layers, _)) = request_layers.split_once("letrequest=links.request();") else {
        return false;
    };
    let Some((_, pagination_layers)) = source.split_once("fnrender_links(") else {
        return false;
    };
    let Some((pagination_layers, _)) = pagination_layers.split_once("fnreserved(") else {
        return false;
    };
    request_layers
        == concat!(
            "source_layers.request,source_layers.view,].into_iter().map(|layer|{layer.iter()",
            ".filter(|(name,_)|!reserved(name)).map(|(name,value)|(name.clone(),links.value(value)))",
            ".collect::<ValueMap<'_>>()});letmarkup=source_layers.markup.iter()",
            ".filter(|(name,_)|!reserved(name)).map(|(key,value)|(key.clone(),Value::html(value.as_str())))",
            ".collect::<ValueMap<'_>>();letlayers=std::iter::once(mail_defaults).chain(layers).chain([markup]);"
        )
        && pagination_layers.contains(concat!(
            "letlayers=[ValueMap::new(),borrowed_map(self.layers.shared),",
            "borrowed_map(self.layers.request),data,];",
            "self.env.render_layers_without_bound_region_selections(name,layers,&self.request())"
        ))
}

fn check_sites(path: &str, source: &str) {
    let source = source.split("\n#[cfg(test)]\nmod ").next().unwrap();
    let code = compact(source);
    for (_, token, _) in BOUNDARIES {
        let allowed = BOUNDARIES
            .iter()
            .find_map(|&(file, site, count)| (file == path && site == *token).then_some(count))
            .unwrap_or(0);
        assert_eq!(
            code.matches(token).count(),
            allowed,
            "{path}: review the view-data boundary {token} and register any injected names"
        );
    }
    assert!(
        match path {
            ENGINE => valid_engine(source),
            PAGINATION => valid_pagination(source),
            "views.rs" =>
                consumes_only(
                    &code,
                    "laravel::view::view(",
                    &[
                        "laravel::view::view(name,data.value)",
                        "laravel::view::view(name,())",
                    ]
                ) && consumes_only(
                    &code,
                    ".with_html(",
                    &[
                        ".with_html(key,render(child)?)",
                        ".with_html(VIEW_OPERATION,Html::raw(wire))",
                    ]
                ),
            "trust.rs" =>
                consumes_only(
                    &code,
                    "laravel::view::view(",
                    &["laravel::view::view(self.name,self.data)",]
                ) && consumes_only(
                    &code,
                    ".with_html(",
                    &[".with_html(TRUST_KEY,Html::raw(record))",]
                ),
            _ => true,
        },
        "{path}: adapter-generated view data must use oxblade::implicit::AdapterVariable"
    );
}

#[test]
fn adapter_view_injection_uses_the_core_registry() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![root.clone()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let relative = path.strip_prefix(&root).unwrap().to_string_lossy();
                check_sites(
                    &relative.replace('\\', "/"),
                    &fs::read_to_string(path).unwrap(),
                );
            }
        }
    }
}

#[test]
fn guard_rejects_an_unregistered_pagination_or_mail_variable() {
    let pagination = include_str!("../src/pagination/integration.rs");
    assert!(valid_pagination(pagination));
    assert!(!valid_pagination(&pagination.replace(
        "self.runtime.render_links",
        r#"fields.insert("unregistered".into(), Value::Null);
           self.runtime.render_links"#,
    )));
    let engine = include_str!("../src/engine.rs");
    assert!(valid_engine(engine));
    assert!(!valid_engine(&engine.replace(
        "let request = links.request();",
        r#"let extra = [("unregistered".into(), Value::Null)].into_iter().collect();
           let layers = layers.chain([extra]);
           let request = links.request();"#,
    )));
}
