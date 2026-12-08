#![allow(clippy::unwrap_used)]

use super::*;
use crate::{
    engine::Environment as RenderEnvironment,
    eval::Eval,
    library,
    loader::MemoryLoader,
    value::{Arg, Callable, Value},
};
use std::sync::{Arc, Mutex};

fn identifiers(source: &str) -> impl Iterator<Item = &str> {
    source.split('"').filter(|text| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'@'))
    })
}

const RUNTIME: &[&str] = &[
    include_str!("../../library.rs"),
    include_str!("../../eval.rs"),
    include_str!("../../eval/range.rs"),
    include_str!("../../eval/statements.rs"),
    include_str!("../../library/translations.rs"),
    include_str!("../../collections.rs"),
    include_str!("../../collections/arrays.rs"),
    include_str!("../../formatting.rs"),
    include_str!("../../formatting/dates.rs"),
    include_str!("../../formatting/numbers.rs"),
    include_str!("../../formatting/php_migration.rs"),
    include_str!("../../formatting/php_strings.rs"),
    include_str!("../../formatting/php_values.rs"),
    include_str!("../../formatting/string_patterns.rs"),
    include_str!("../../formatting/strings.rs"),
    include_str!("../../render/components/mod.rs"),
    include_str!("../../render/components/attributes.rs"),
    include_str!("../../render/errors.rs"),
];

fn names() -> BTreeSet<&'static str> {
    // Candidate names come from dispatch and signature sources, so either side can add
    // names without updating a test list. Probe dispatch to discard other string literals.
    RUNTIME
        .iter()
        .flat_map(|source| identifiers(source))
        .chain(identifiers(include_str!("../signatures.rs")))
        .collect()
}

#[test]
fn function_dispatch_and_checker_agree() {
    let names = names();
    let mut differences = Vec::new();
    let runtime = Eval::new([]);
    for namespace in ["", "str::", "number::", "php::", "arr::", "collection::"] {
        for name in &names {
            if !namespace.is_empty() && name.contains("::") {
                continue;
            }
            let name = format!("{namespace}{name}");
            let dispatched = match runtime.function(&name, vec![]) {
                Ok(_) => true,
                Err(error) => error.message != format!("unknown function `{name}`"),
            } || name == "format"; // The evaluator handles this before function lookup.
            let checked = helper(&name).is_some();
            if !dispatched && adapter_helper(&name).is_some() {
                // The adapter test checks these names against its framework registrations.
                continue;
            }
            if dispatched != checked {
                differences.push((name, dispatched, checked));
            }
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

struct Callback;

impl<'a> Callable<'a> for Callback {
    fn call(&mut self, _: &[Value<'a>]) -> crate::error::Result<Value<'a>> {
        Ok(Value::Bool(true))
    }
}

fn probe(receiver: &Value<'_>, name: &str) -> bool {
    (0..=3).any(|count| {
        let args = (0..count).map(|_| Arg::Value(Value::Null)).collect();
        recognized(library::method(name, receiver, args))
    }) || recognized(library::method(
        name,
        receiver,
        vec![Arg::Closure(&mut Callback)],
    )) || recognized(library::method(
        name,
        receiver,
        vec![Arg::Value(Value::Bool(true)), Arg::Closure(&mut Callback)],
    ))
}

fn recognized(result: Option<crate::error::Result<Value<'_>>>) -> bool {
    result.is_some_and(|result| match result {
        Ok(_) => true,
        Err(error) => {
            !error.message.starts_with("invalid attribute bag method")
                && !error.message.starts_with("invalid errors method:")
        }
    })
}

fn method_checked(ty: &Ty, name: &str) -> bool {
    fixed_method(ty, name).is_some()
        || match ty {
            Ty::String | Ty::Html | Ty::Slot => name == "has_actual_content" && *ty == Ty::Slot,
            Ty::Attributes => matches!(name, "when" | "unless" | "filter"),
            Ty::List(..) | Ty::Map(..) => {
                let keyed = matches!(ty, Ty::Map(..));
                let collection = Collection {
                    item: Ty::Int,
                    list: !keyed,
                    map_key: keyed.then_some(Ty::String),
                    positions: None,
                };
                collection_signature(name, 0, &collection).is_some()
                    || crate::collections::method_arity(name).is_some()
            }
            _ => false,
        }
}

fn method_differences(names: &BTreeSet<&str>, receiver: &Value<'_>, ty: &Ty) -> Vec<String> {
    names
        .iter()
        .filter_map(|&name| {
            let runtime = probe(receiver, name);
            let checked = method_checked(ty, name);
            // Dispatch attempts display for every receiver, including non-printable objects and arrays.
            if runtime != checked && name != "to_string" {
                Some(format!(
                    "{}.{name}: runtime={runtime}, checker={checked}",
                    ty.label()
                ))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn method_dispatch_and_checker_agree() {
    let names = names();
    #[cfg(feature = "format")]
    let mut differences = {
        let derived_dates = names
            .iter()
            .filter(|name| name.ends_with('_'))
            .flat_map(|prefix| {
                names.iter().flat_map(move |unit| {
                    ["", "s", "_with", "_no_overflow", "_with_overflow"]
                        .map(|suffix| format!("{prefix}{unit}{suffix}"))
                })
            })
            .collect::<BTreeSet<_>>();
        let date_names = names
            .iter()
            .copied()
            .chain(derived_dates.iter().map(String::as_str))
            .collect();
        let date = library::function(
            "date",
            vec![Arg::Value(Value::string("2026-01-03T00:00:00Z"))],
        )
        .unwrap()
        .unwrap();
        method_differences(&date_names, &date, &Ty::Date)
    };
    #[cfg(not(feature = "format"))]
    let mut differences = Vec::new();
    let receivers = [
        (Value::string("sample"), Ty::String),
        (Value::html("sample"), Ty::Html),
        (Value::Int(3), Ty::Int),
        (Value::Float(3.0), Ty::Float),
        (Value::List(vec![]), Ty::list(Ty::Int)),
        (Value::Map(Default::default()), Ty::map(Ty::String, Ty::Int)),
        (
            crate::render::errors::error_bag(Default::default(), "default"),
            Ty::Errors,
        ),
    ];
    for (receiver, ty) in receivers {
        differences.extend(method_differences(&names, &receiver, &ty));
    }

    let component_differences = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::clone(&component_differences);
    let env = RenderEnvironment::builder(
        MemoryLoader::new().view("components.parity", "{{ probe(attributes, slot, (1..3)) }}"),
    )
    .helper(
        "probe",
        Arc::new(move |args| {
            for (receiver, ty) in args.iter().zip([Ty::Attributes, Ty::Slot, Ty::Range]) {
                output
                    .lock()
                    .unwrap()
                    .extend(method_differences(&names, receiver, &ty));
            }
            Ok(Value::Null)
        }),
    )
    .build();
    env.render_str("<x-parity />", Default::default()).unwrap();
    differences.append(&mut component_differences.lock().unwrap());

    assert!(differences.is_empty(), "{differences:#?}");
}

#[test]
fn reserved_attribute_bag_method_inventory_matches_runtime_and_checker() {
    let native = crate::render::components::NATIVE_ATTRIBUTE_BAG_METHODS;
    let universal = crate::render::components::UNIVERSAL_EVALUATOR_METHODS;
    assert!(
        native.windows(2).all(|pair| pair[0] < pair[1]),
        "NATIVE_ATTRIBUTE_BAG_METHODS must be strictly sorted for binary_search"
    );
    assert!(
        universal.windows(2).all(|pair| pair[0] < pair[1]),
        "UNIVERSAL_EVALUATOR_METHODS must be strictly sorted for binary_search"
    );

    let names = names();
    let bag = Value::object(crate::attributes::AttributeBag::default());
    for &name in &names {
        let runtime = probe(&bag, name);
        let checked = method_checked(&Ty::Attributes, name);
        let listed = native.binary_search(&name).is_ok();
        assert_eq!(
            runtime, listed,
            "native attribute bag inventory mismatch with runtime for `{name}`"
        );
        assert_eq!(
            checked, listed,
            "native attribute bag inventory mismatch with checker for `{name}`"
        );
    }
    for required in ["parse", "is_some", "is_none", "to_string", "unwrap_or"] {
        assert!(
            crate::render::components::is_reserved_attribute_bag_method(required),
            "universal evaluator op `{required}` must be reserved on attribute bags"
        );
    }
}
