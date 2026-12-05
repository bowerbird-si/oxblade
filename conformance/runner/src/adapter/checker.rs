use std::collections::BTreeMap;

use oxblade::{
    ast::Template,
    check::{
        Checker, ClassComponentCheck, ComponentDefinition, DiagnosticKind, Resolver, Scope,
        Signature,
    },
    shape::{Shape, TypeDesc, TypeRegistry},
    span::SourceMap,
};

use super::*;

struct FixtureResolver<'a> {
    env: &'a Environment<CaseLoader<'a>>,
    views: BTreeMap<String, Template>,
    classes: BTreeMap<String, ClassComponentCheck>,
    scopes: BTreeMap<String, Vec<Scope>>,
}

impl Resolver for FixtureResolver<'_> {
    fn include(&self, name: &str) -> Option<&Template> {
        self.views.get(&name.replace('/', "."))
    }

    fn component(&self, name: &str) -> Option<ComponentDefinition<'_>> {
        if let Some(class) = self.class_component(name) {
            return Some(ComponentDefinition {
                props: Some(class.props().clone()),
                ..Default::default()
            });
        }
        let template = if let Some(alias) = self.env.registered_component_alias(name) {
            self.include(alias)
        } else {
            self.env
                .anonymous_component_candidates(name)
                .iter()
                .find_map(|name| self.include(name))
        }?;
        Some(ComponentDefinition {
            template: Some(template),
            ..Default::default()
        })
    }

    fn has_complete_view_sources(&self, _: &str) -> bool {
        true
    }

    fn has_runtime_component(&self, name: &str) -> bool {
        self.env.has_prefix_component(name)
    }

    fn debug_directives(&self) -> bool {
        self.env.debug_directives_enabled()
    }

    fn class_component(&self, name: &str) -> Option<&ClassComponentCheck> {
        self.classes
            .get(self.env.registered_component_alias(name).unwrap_or(name))
    }

    fn view_scopes(&self, name: &str) -> &[Scope] {
        self.scopes.get(name).map_or(&[], Vec::as_slice)
    }

    fn has_helper(&self, name: &str) -> bool {
        self.env.has_registered_helper(name)
    }

    fn has_function_directive(&self, name: &str) -> bool {
        self.env.has_function_directive(name)
    }

    fn include_alias(&self, name: &str) -> Option<&str> {
        self.env.registered_include_alias(name)
    }
}

fn fixture_type(value: &Value<'_>) -> TypeDesc {
    match value {
        Value::Null | Value::Json(Json::Null) => TypeDesc::Null,
        Value::Int(_) => TypeDesc::Int,
        Value::Float(_) => TypeDesc::Float,
        Value::Json(Json::Number(number)) if number.is_i64() => TypeDesc::Int,
        Value::Json(Json::Number(_)) => TypeDesc::Float,
        Value::Bool(_) | Value::Json(Json::Bool(_)) => TypeDesc::Bool,
        Value::Str(_) | Value::Json(Json::String(_)) => TypeDesc::String,
        Value::Html(_) => TypeDesc::Html,
        Value::List(items) => TypeDesc::List {
            element: Box::new(common_type(items.iter())),
            length: None,
        },
        // Fixture maps represent PHP arrays, not closed Rust records. Runtime
        // objects (paginators, dates, receiver callbacks) have no JSON shape.
        _ => TypeDesc::Any,
    }
}

fn common_type<'a, 'v: 'a>(values: impl Iterator<Item = &'a Value<'v>>) -> TypeDesc {
    let mut types = values.map(fixture_type);
    let first = types.next().unwrap_or(TypeDesc::Any);
    if types.all(|ty| ty == first) {
        first
    } else {
        TypeDesc::Any
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn rendered_corpus_has_no_checker_errors() {
    let cases = crate::load_cases(&crate::default_cases_dir()).unwrap();
    let mut failures = Vec::new();
    let mut checked = 0;
    for case in &cases {
        let result = with_fixture(case, |env, data, settings, fragment| {
            let scope = Scope::from(
                data.iter()
                    .map(|(name, value)| (name.clone(), fixture_type(value)))
                    .collect::<BTreeMap<_, _>>(),
            );
            match (
                &case.expected,
                render_case_view(env, case, data, settings, fragment),
            ) {
                (Expected::Html(_), Ok(_)) => {}
                (Expected::Error(category), Err(error))
                    if error_category(&error) == Some(category.as_str()) =>
                {
                    return Ok(());
                }
                (_, result) => {
                    return Err(format!(
                        "render outcome differs from the fixture: {result:?}"
                    ));
                }
            }
            let loader = CaseLoader(case);
            let mut sources = SourceMap::new();
            let paths = case.views.iter().filter_map(|view| {
                let path = view.path.to_str()?.strip_suffix(".blade.html")?;
                Some(if let Some(package) = path.strip_prefix("packages/") {
                    format!("fixture::{}", package.replace('/', "."))
                } else {
                    path.replace('/', ".")
                })
            });
            let views: BTreeMap<_, _> = [
                "template",
                "pagination::bootstrap-4",
                "pagination::bootstrap-5",
                "pagination::default",
                "pagination::simple-default",
                "pagination::simple-bootstrap-4",
                "pagination::simple-bootstrap-5",
                "pagination::tailwind",
                "pagination::simple-tailwind",
                "pagination::bootstrap-3",
                "pagination::simple-bootstrap-3",
                "pagination::semantic-ui",
            ]
            .into_iter()
            .map(str::to_owned)
            .chain(paths)
            .map(|name| {
                let source = loader.load(&name).map_err(|error| error.to_string())?;
                let parsed = env
                    .parse_source(&source, &mut sources)
                    .map_err(|error| error.to_string())?;
                if !parsed.errors.is_empty() {
                    return Err(format!("{name}: {:?}", parsed.errors));
                }
                Ok((name, parsed.template))
            })
            .collect::<Result<_, String>>()?;
            let mut registry = TypeRegistry::default();
            let classes = env.class_component_checks(&mut registry);
            let _: TypeDesc = FixtureDestination::serialize_shape(&mut registry);
            let callback_shapes = views
                .keys()
                .map(|name| (name.clone(), env.view_shapes(name, &mut registry)))
                .collect::<Vec<_>>();
            let shape_checker = Checker::new(&registry, &sources, &());
            let mut scopes = BTreeMap::from([("template".into(), vec![scope])]);
            for (name, shapes) in callback_shapes {
                scopes
                    .entry(name)
                    .or_default()
                    .extend(shapes.into_iter().map(|shape| shape_checker.scope(shape)));
            }
            let resolver = FixtureResolver {
                env,
                views,
                classes,
                scopes,
            };
            let mut checker = Checker::new(&registry, &sources, &resolver);
            checker.warn_unused_fields = false;
            env.configure_checker(&mut checker);
            // These fixture receiver methods have real render contracts but no typed
            // registration. Supply exactly those contracts rather than ignoring their calls.
            checker.methods.insert(
                ("crate::money::ExchangeRates".into(), "convert".into()),
                Signature::new(
                    vec![TypeDesc::Int, TypeDesc::String, TypeDesc::String],
                    TypeDesc::Int,
                ),
            );
            checker.methods.insert(
                (
                    std::any::type_name::<FixtureDestination>().into(),
                    "title".into(),
                ),
                Signature::new(vec![TypeDesc::String], TypeDesc::String),
            );
            // These are runtime data samples, not declared Rust View models. Check them
            // as discovered sources with available shape information layered onto the root.
            let report = checker.check_all_views([], [("template", &resolver.views["template"])]);
            checked += 1;
            let mut actual = report
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.kind == DiagnosticKind::Error)
                .map(|diagnostic| (diagnostic.code, diagnostic.message.as_str()))
                .collect::<Vec<_>>();
            actual.sort_unstable();
            let mut expected = expected_checker_errors(&case.id).to_vec();
            expected.sort_unstable();
            if actual != expected {
                failures.push(format!(
                    "{}: expected {expected:?}, found {actual:?}\n{}",
                    case.id,
                    report.render(&sources),
                ));
            }
            Ok(())
        });
        if let Err(error) = result {
            failures.push(format!("{}: {error}", case.id));
        }
    }
    assert_eq!(
        checked,
        cases
            .iter()
            .filter(|case| matches!(case.expected, Expected::Html(_)))
            .count(),
        "every successful fixture must be checked: {}",
        failures.join("\n")
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// These are intentional differences between static checking and a successful render on one input.
// Compare the whole multiset of error codes and messages: a missing, repeated, or extra error fails.
fn expected_checker_errors(case: &str) -> &'static [(&'static str, &'static str)] {
    const DEBUG: (&str, &str) = ("debug-directive", "debug directive remains in the template");
    const OPTION_EQ: (&str, &str) = (
        "operator-types",
        "Eq cannot combine Option<String> and String",
    );
    if let Some(case) = case.strip_prefix("compiler-whitespace/") {
        let suffixes = [
            "cr",
            "crlf",
            "double-lf",
            "eof",
            "inline",
            "mixed-case",
            "no-break-space",
            "padded-crlf",
            "tab",
        ];
        let variant = |base: &str| {
            case.strip_prefix(base)
                .is_some_and(|suffix| suffixes.contains(&suffix))
        };
        // Production policy forbids debug directives even in an inactive branch.
        if variant("inactive-debug-") {
            return &[DEBUG, DEBUG];
        }
        // A statically named non-optional include is checked independently of its guard.
        if variant("include-when-") || variant("include-unless-") {
            return &[("missing-include", "cannot resolve template absent")];
        }
    }
    match case {
        "directives/dump-and-dd-in-inactive-branch" => &[DEBUG, DEBUG],
        // The checker never runs should_render. It checks the first alert's view
        // without a label, although the constructor gate skips that tag in this fixture.
        "components/class-skips-slots" => &[("unknown-name", "unknown name `label`")],
        // The same hook skips the alert before it tries to load the known missing source.
        // The static contract still requires that source for any invocation that renders.
        "directives/component-skips-slot" => &[(
            "missing-class-view",
            "class component `<x-alert>` cannot resolve view `components.alert`",
        )],
        // A successful sample does not rule out false from these fallible formatting helpers.
        "formatting/number-locales-and-spelling" => &[
            (
                "operator-types",
                "Add cannot combine String | Bool and String",
            ),
            (
                "operator-types",
                "Add cannot combine String | Bool and String | Bool",
            ),
        ],
        "formatting/php-escaping-and-codecs" => &[(
            "operator-types",
            "Add cannot combine String and String | Bool",
        )],
        // PHP-style mixed arms may render for these inputs, but Rust expressions require
        // compatible branch types. php::echo does not change the type rules inside its operand.
        "issue-31/prop-echo-branches" => &[("branch-type", "branch types String and Bool differ")],
        "issue-31/untyped-props" => &[("branch-type", "branch types String and Int differ")],
        // These icon-view comparisons need to guard or unwrap their optional props.
        "spec-syntax/05-panel"
        | "spec-syntax/06-header"
        | "spec-syntax/11-alpine"
        | "spec-syntax/15-ws" => &[OPTION_EQ, OPTION_EQ],
        // A lazy fallback may avoid the TODO on this input, but the migration marker is an error.
        "wp23/attribute-bag" => &[("migration-todo", "unresolved migration TODO")],
        _ => &[],
    }
}
