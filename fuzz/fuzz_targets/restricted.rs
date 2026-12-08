//! Restricted policy fuzz target: arbitrary templates and JSON never panic,
//! always bound output and diagnostics, and agree between cold and warm calls.
//!
//! Input layout: `template_a [\0 json [\0 template_b]]`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxblade::engine::{EnvironmentBuilder, RestrictedPolicy};

const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_DIAG_BYTES: usize = 256;

fuzz_target!(|data: &[u8]| {
    let mut parts = data.splitn(3, |&b| b == 0);
    let template_a = match parts.next().and_then(|s| std::str::from_utf8(s).ok()) {
        Some(s) => s,
        None => return,
    };
    let json_bytes = parts.next().unwrap_or(b"{}");
    let template_b = parts.next().and_then(|s| std::str::from_utf8(s).ok());

    let map = match serde_json::from_slice::<serde_json::Value>(json_bytes) {
        Ok(serde_json::Value::Object(map)) => map,
        Ok(other) => {
            let mut m = serde_json::Map::new();
            m.insert("v".into(), other);
            m
        }
        Err(_) => serde_json::Map::new(),
    };

    let env = EnvironmentBuilder::restricted(RestrictedPolicy::v1()).build();

    let check_cold = env.check_str(template_a);
    if let Err(ref err) = check_cold {
        assert!(
            err.message.len() <= MAX_DIAG_BYTES,
            "diagnostic exceeded bound: {}",
            err.message.len()
        );
    }

    let cold = env.render_str(template_a, &map);
    let warm = env.render_str(template_a, &map);
    match (&cold, &warm) {
        (Ok(a), Ok(b)) => {
            assert_eq!(a, b, "cold and warm restricted render diverged");
            assert!(
                a.len() <= MAX_OUTPUT_BYTES,
                "output limit exceeded: {}",
                a.len()
            );
            // A warm check on an already-admitted source must also succeed.
            assert!(env.check_str(template_a).is_ok());
        }
        (Err(a), Err(b)) => {
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.message, b.message);
            assert!(a.message.len() <= MAX_DIAG_BYTES);
        }
        _ => panic!("cold and warm restricted render outcome differed"),
    }

    if let Some(template_b) = template_b {
        let second = env.render_str(template_b, &map);
        match second {
            Ok(html) => assert!(html.len() <= MAX_OUTPUT_BYTES),
            Err(err) => assert!(err.message.len() <= MAX_DIAG_BYTES),
        }
        // Re-running template_a after possible slot replacement must match the original result.
        let after = env.render_str(template_a, &map);
        match (&cold, &after) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(a), Err(b)) => {
                assert_eq!(a.kind, b.kind);
                assert_eq!(a.message, b.message);
            }
            _ => panic!("render outcome changed after slot replacement"),
        }
    }
});
