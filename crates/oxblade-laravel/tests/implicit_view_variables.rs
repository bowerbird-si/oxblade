#![allow(missing_docs, clippy::unwrap_used)] // Test code may unwrap.

use std::{collections::BTreeSet, fs, path::Path};

const ENGINE: &str = "engine.rs";
const PAGINATION: &str = "pagination/integration.rs";

// Inventory the adapter's direct view-data boundaries. A new boundary must
// either forward caller data unchanged or use the core adapter-variable API.
const BOUNDARIES: &[(&str, &str, usize)] = &[
    (ENGINE, "ValueMap::", 2),
    (ENGINE, "collect::<ValueMap", 2),
    (PAGINATION, "ValueMap::", 1),
    (PAGINATION, ".render_links(", 1),
    (PAGINATION, ".render_links_value(", 1),
    (ENGINE, ".render_links(", 1),
    (ENGINE, ".render_section_layers(", 1),
    (ENGINE, ".render_fragment_layers(", 1),
    (ENGINE, ".render_each_layers(", 1),
    (ENGINE, ".render_layers(", 1),
    (ENGINE, ".render_marked_layers(", 1),
    (ENGINE, ".__adapter_render_layers_with_top_level(", 1), // Explicit caller-supplied top-level native values (#100).
    (ENGINE, ".__adapter_render_marked_layers_with_top_level(", 1), // Explicit caller-supplied top-level native values on marked views.
    (ENGINE, ".__adapter_render_with_top_level(", 1), // Explicit caller-supplied top-level native values on regions.
    (ENGINE, ".__adapter_render_marked_with_top_level(", 1), // Explicit caller-supplied top-level native values on marked regions.
    (ENGINE, ".__adapter_prepare_response_with_top_level(", 1), // Explicit caller-supplied top-level native values on region responses.
    (ENGINE, ".render_layers_without_bound_region_selections(", 1),
    (
        ENGINE,
        ".render_marked_layers_without_bound_region_selections(",
        1,
    ),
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

// These are complete, audited token streams, not excerpts around the render
// calls. A change anywhere in these functions requires auditing the data passed
// to the renderer again. New adapter-owned keys must use AdapterVariable; the
// existing raw keys are caller passthrough or reserved transport fields.
const GUARDED_FUNCTIONS: &[(&str, &str, &str)] = &[
    (
        ENGINE,
        "prepare_framework_input",
        // Audited: packages framework template layers and caller-supplied native_values without injecting adapter-owned keys.
        "3e4420a7ba72820b3f2d0be58d85050cb833db69d67022830d66ccc2bbf99f71",
    ),
    (
        ENGINE,
        "render_framework_template",
        // Audited: forwards caller-supplied native_values passthrough (#100) and RenderMode (#130); no adapter-owned keys.
        "832593178606bedb2881cb786312726945e4f379782d1b07605e5c2eda141703",
    ),
    (
        ENGINE,
        "render_selected",
        // Audited: forwards caller-supplied native_values passthrough without injecting adapter-owned keys.
        "a87ddd8611a84daed56ca2fb7e7918bdd7ea9d02a862735bcad1db30910ba69c",
    ),
    (
        ENGINE,
        "render_selected_region",
        // Audited: enters RouteAliasScope and forwards caller-supplied top_level native values to region renderers without adapter-owned keys.
        "6c663d032a852c68fa55cad5cb3d50323d6f5f08871544af1f725897a5dd158d",
    ),
    (
        ENGINE,
        "collect_view_layers",
        // Audited: builds mail defaults via AdapterVariable::layer and forwards non-reserved caller data and markup layers unchanged.
        "baa8d234daa61d976cba560c4e1059ce8c60407a13740d4954b6c8c97c9f1370",
    ),
    (
        ENGINE,
        "render_marked_view",
        // Audited: forwards caller layers and optional top_level native values to marked renderers without injecting adapter-owned keys.
        "65ce2f4df89616d0b352381ecf825145c95cbe3609f0f3cac8dc0f584411a877",
    ),
    (
        ENGINE,
        "render_operation_view",
        // Audited: forwards caller layers to section, fragment, and each renderers without injecting adapter-owned keys.
        "8306e1399dd6853d52cfd40d77f110eedc89cd31370ff64109f0b87fa8b03bf6",
    ),
    (
        ENGINE,
        "render_response_view",
        // Audited: forwards caller layers to response renderer and discards deferred markers before mail finalization without adapter-owned keys.
        "4711e3eec1a61c23595492116a56d6972768298070a5fdd0835ea0a28a8f5c12",
    ),
    (
        ENGINE,
        "render_plain_view",
        // Audited: forwards caller layers and optional top_level native values to plain renderers without injecting adapter-owned keys.
        "0c2b62d20bc3710a0e95a4fa007799cec5d3be97c0bd17cc1d03440e82a98aa8",
    ),
    (
        ENGINE,
        "prepare_view_render",
        // Audited: validates caller layers and dispatches selected-region or compile-only paths without injecting adapter-owned keys.
        "6bb3829ab7ed261fbc874581efe4f2362d904e98ceff278d1b230c8bbb09a9e8",
    ),
    (
        ENGINE,
        "dispatch_prepared_render",
        // Audited: routes caller layers and native_values to the matching marked, operation, response, or plain renderer without adapter-owned keys.
        "141ab863dc4a7e03f4cbf7600dc1e281afc6e062f7d05fdc54cc778c1f5c3601",
    ),
    (
        ENGINE,
        "render_template",
        // Audited: enters RouteAliasScope (#120), sets RenderContext::marked, and coordinates prepared view rendering without injecting adapter-owned keys.
        "1f5005c6bbc4f3599144460dd84b2cfa6d083c3c35cc22e973c6d08d9fffddac",
    ),
    (
        ENGINE,
        "request_context",
        // Audited: unchanged request-context field population after making RequestContext #[non_exhaustive].
        "e977870f2ba03cbcf8eba94ad8e1aed0515463dd106a57dda0af10a4bfd48df3",
    ),
    (
        ENGINE,
        "link_layers",
        // Audited: forwards shared, request, and paginator data layers unchanged; no adapter-owned keys.
        "3ba46c3bef05671b6c1f7a4c22e604f449bfe98878cd5c2631fab88ad55e7423",
    ),
    (
        ENGINE,
        "render_links",
        "410d1dae1cfe66f0a725961a30559e613a2a4b46bfc61475dbee0cc055b456c4",
    ),
    (
        ENGINE,
        "render_links_value",
        // Audited: delegates to render_links or render_marked_layers_without_bound_region_selections using link_layers.
        "ef13d2883edcbe5a58f76febd476da9eb6b0a99bcae83703abecc70aace0f227",
    ),
    (
        ENGINE,
        "borrowed_map",
        "be0aa0760e97743fd3d82ca91fa0a8c29136dd8b75488f3d2ba03704a8e6fd88",
    ),
    (
        ENGINE,
        "markdown_mail",
        "d1292fbb6e27be43e39bd8fc819c2ac5ae64d9b6aeff32509055177a0393e86e",
    ),
    (
        PAGINATION,
        "links",
        "be36a7f888267366ec910a2357cb5d519f6d18cd76c00db57f7f09f177528f29",
    ),
    (
        "views.rs",
        "first",
        "f001e4dbc0b6bb48d0ec596012bbaec9db85feb5e145e3476da260118e55038f",
    ),
    (
        "views.rs",
        "nest",
        "b1e68616a249fecb2b33eb327042d4150be6d5734161eee344483af03a5360eb",
    ),
    (
        "views.rs",
        "render_each",
        "92cbc10e4620affaa902f580e1e28d5e1b62bc830da8e2ca8cc8ecb480cb4f1f",
    ),
    (
        "views.rs",
        "run",
        "b89bec1c6bf01e57e6cfc04e8bcbdcdf731b9d3ea0310a74cd079b694ddc2c77",
    ),
    (
        "trust.rs",
        "with",
        "069cb3dbd2184e48487b8dd07ccba68850cee38fae41f51dae20b9c0cf64efa5",
    ),
    (
        "trust.rs",
        "build",
        "9bb4d95a652d8d9d452d9fd6198cdbda979f8ec0c6e6131d10436c5edfc1ccb3",
    ),
];

fn quoted(source: &str, quote: u8) -> usize {
    let mut escaped = false;
    for (offset, byte) in source.bytes().enumerate().skip(1) {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == quote {
            return offset + 1;
        }
    }
    panic!("unterminated quoted literal");
}

fn raw_string_len(source: &str) -> Option<usize> {
    let after_r = source
        .strip_prefix("br")
        .or_else(|| source.strip_prefix("cr"))
        .or_else(|| source.strip_prefix('r'))?;
    let hashes = after_r.bytes().take_while(|byte| *byte == b'#').count();
    let content = after_r[hashes..].strip_prefix('"')?;
    let end = content.find(&format!("\"{}", "#".repeat(hashes))).unwrap();
    Some(source.len() - content.len() + end + 1 + hashes)
}

fn skip_block_comment(source: &str) -> usize {
    let mut cursor = 2;
    let mut depth = 1;
    let bytes = source.as_bytes();
    while depth != 0 {
        match bytes.get(cursor..cursor + 2).unwrap() {
            b"/*" => {
                depth += 1;
                cursor += 2;
            }
            b"*/" => {
                depth -= 1;
                cursor += 2;
            }
            _ => cursor += 1,
        }
    }
    cursor
}

fn tokens(mut source: &str) -> Vec<&str> {
    const JOINT: &[&str] = &[
        "<<=", ">>=", "..=", "...", "::", "->", "=>", "..", "&&", "||", "<<", ">>", "==", "!=",
        "<=", ">=", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=",
    ];
    let word = |ch: char| ch == '_' || ch.is_alphanumeric();
    let mut result = Vec::new();
    loop {
        source = source.trim_start();
        let Some(ch) = source.chars().next() else {
            return result;
        };
        if source.starts_with("//") {
            source = &source[source.find('\n').unwrap_or(source.len())..];
            continue;
        }
        if source.starts_with("/*") {
            source = &source[skip_block_comment(source)..];
            continue;
        }
        let len = if let Some(len) = raw_string_len(source) {
            len
        } else if ch == '"' {
            quoted(source, b'"')
        } else if source.starts_with("b\"") || source.starts_with("c\"") {
            1 + quoted(&source[1..], b'"')
        } else if source.starts_with("b'") {
            1 + quoted(&source[1..], b'\'')
        } else if let Some(rest) = source.strip_prefix('\'') {
            // A bare apostrophe before an identifier starts a lifetime or
            // label. A character literal ends after one character or escape.
            if rest.starts_with('\\')
                || rest
                    .chars()
                    .next()
                    .is_some_and(|c| rest[c.len_utf8()..].starts_with('\''))
            {
                quoted(source, b'\'')
            } else {
                1
            }
        } else if word(ch) {
            source.find(|ch| !word(ch)).unwrap_or(source.len())
        } else {
            JOINT
                .iter()
                .find(|punct| source.starts_with(**punct))
                .map_or_else(|| ch.len_utf8(), |punct| punct.len())
        };
        let (token, rest) = source.split_at(len);
        result.push(token);
        source = rest;
    }
}

fn production_tokens(source: &str) -> Vec<&str> {
    let mut code = tokens(source);
    if let Some(test_module) = code
        .windows(8)
        .position(|window| window == ["#", "[", "cfg", "(", "test", ")", "]", "mod"])
    {
        code.truncate(test_module);
    }
    code
}

fn body_start(signature: &[&str]) -> Option<usize> {
    let mut groups = Vec::new();
    let mut angles: usize = 0;
    for (offset, token) in signature.iter().copied().enumerate() {
        match token {
            "{" if groups.is_empty() && angles == 0 => return Some(offset),
            ";" if groups.is_empty() && angles == 0 => return None,
            "(" => groups.push(")"),
            "[" => groups.push("]"),
            "{" => groups.push("}"),
            ")" | "]" | "}" if groups.pop()? != token => return None,
            "<" if groups.is_empty() => angles += 1,
            ">" if groups.is_empty() => angles = angles.checked_sub(1)?,
            ">>" if groups.is_empty() => angles = angles.checked_sub(2)?,
            _ => {}
        }
    }
    None
}

fn function_tokens<'a>(code: &'a [&str], name: &str) -> Option<&'a [&'a str]> {
    let mut matches = code.windows(3).enumerate().filter(|(_, window)| {
        window[0] == "fn" && window[1] == name && matches!(window[2], "(" | "<")
    });
    let (start, _) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let tail = &code[start..];
    let begin = body_start(tail)?;
    let mut depth = 0;
    for (offset, token) in tail.iter().enumerate().skip(begin) {
        match *token {
            "{" => depth += 1,
            "}" => {
                depth -= 1;
                if depth == 0 {
                    return Some(&tail[..=offset]);
                }
            }
            _ => {}
        }
    }
    None
}

fn fingerprint(function: &[&str]) -> String {
    let mut hash = blake3::Hasher::new();
    for token in function {
        hash.update(&(token.len() as u64).to_le_bytes());
        hash.update(token.as_bytes());
    }
    hash.finalize().to_hex().to_string()
}

fn violations(path: &str, source: &str) -> Vec<String> {
    // Rust normalizes physical CRLF before tokenizing literals.
    let source = source.replace("\r\n", "\n");
    let code = production_tokens(&source);
    let mut errors = Vec::new();
    for boundary in BOUNDARIES
        .iter()
        .map(|(_, token, _)| *token)
        .collect::<BTreeSet<_>>()
    {
        let allowed = BOUNDARIES
            .iter()
            .find_map(|&(file, site, count)| (file == path && site == boundary).then_some(count))
            .unwrap_or(0);
        let pattern = tokens(boundary);
        let count = code
            .windows(pattern.len())
            .filter(|window| *window == pattern)
            .count();
        if count != allowed {
            errors.push(format!(
                "{path}: {count} uses of {boundary}, expected {allowed}"
            ));
        }
    }
    for &(_, name, approved) in GUARDED_FUNCTIONS
        .iter()
        .filter(|(file, _, _)| *file == path)
    {
        let Some(function) = function_tokens(&code, name) else {
            errors.push(format!(
                "{path}: expected exactly one complete {name} function"
            ));
            continue;
        };
        let actual = fingerprint(function);
        if approved != actual {
            errors.push(format!(
                "{path}::{name}: unaudited view-data flow (fingerprint {actual})"
            ));
        }
    }
    errors
}

#[test]
fn adapter_view_injection_uses_the_core_registry() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![root.clone()];
    let mut errors = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let relative = path.strip_prefix(&root).unwrap().to_string_lossy();
                errors.extend(violations(
                    &relative.replace('\\', "/"),
                    &fs::read_to_string(path).unwrap(),
                ));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "review view-data flow and use oxblade::implicit::AdapterVariable for new injected names:\n{}",
        errors.join("\n"),
    );
}

#[test]
fn guard_rejects_unregistered_view_data_anywhere_in_a_guarded_function() {
    let engine = include_str!("../src/engine.rs");
    let pagination = include_str!("../src/pagination/integration.rs");
    for (path, source, needle, replacement, function) in [
        (
            ENGINE,
            engine,
            "fn link_layers(&self, data: ValueMap<'a>) -> [ValueMap<'a>; 4] {\n        [\n            ValueMap::new(),",
            r#"fn link_layers(&self, mut data: ValueMap<'a>) -> [ValueMap<'a>; 4] {
        data.insert("unregistered".into(), Value::Null);
        [
            ValueMap::new(),"#,
            "link_layers",
        ),
        (
            ENGINE,
            engine,
            "let mut layers = Vec::with_capacity(5);",
            r#"let mut layers = Vec::with_capacity(6);
        layers.push([("unregistered".into(), Value::Null)].into_iter().collect());"#,
            "collect_view_layers",
        ),
        (
            ENGINE,
            engine,
            "let rendered = match operation {",
            r#"let extra = [("unregistered".into(), Value::Null)].into_iter().collect();
        let mut layers = layers;
        layers.push(extra);
        let rendered = match operation {"#,
            "render_operation_view",
        ),
        (
            PAGINATION,
            pagination,
            "self.runtime.render_links",
            r#"fields.insert("unregistered".into(), Value::Null);
        self.runtime.render_links"#,
            "links",
        ),
    ] {
        assert!(violations(path, source).is_empty());
        assert_eq!(source.matches(needle).count(), 1);
        let mutated = source.replacen(needle, replacement, 1);
        let errors = violations(path, &mutated);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with(&format!("{path}::{function}: ")),
            "{errors:?}"
        );
    }
}

#[test]
fn token_scan_keeps_literals_and_ignores_comment_braces() {
    let source = r###"fn sample<'a>(s: &'a str) { let braces = r#"{x}"#; let ch = '}'; }"###;
    let formatted = source.replace("let braces", "/* } /* { */ */\nlet  braces");
    let changed = source.replace("{x}", "{ x }");
    let code = tokens(source);
    let original = fingerprint(function_tokens(&code, "sample").unwrap());
    assert_eq!(
        original,
        fingerprint(function_tokens(&tokens(&formatted), "sample").unwrap())
    );
    assert_ne!(
        tokens("data!(key => value)"),
        tokens("data!(key = > value)")
    );
    let constrained = tokens("fn example() where [u8; { 3 }]: Sized { emit(); } fn next() {}");
    let reviewed = function_tokens(&constrained, "example").unwrap();
    assert!(reviewed.ends_with(&["{", "emit", "(", ")", ";", "}"]));
    assert_ne!(
        original,
        fingerprint(function_tokens(&tokens(&changed), "sample").unwrap())
    );
}
