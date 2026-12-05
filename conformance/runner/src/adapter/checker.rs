use std::collections::BTreeMap;

use oxblade::{
    ast::Template,
    check::{
        Checker, ClassComponentCheck, ComponentDefinition, Diagnostic, DiagnosticKind, Resolver,
        Scope, Signature,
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
            match render_case_view(env, case, data, settings, fragment) {
                Ok(_) => {}
                Err(_) if matches!(case.expected, Expected::Error(_)) => return Ok(()),
                Err(error) => return Err(format!("render failed: {error}")),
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
            for diagnostic in report
                .diagnostics
                .iter()
                .filter(|d| d.kind == DiagnosticKind::Error && !known_error(&case.id, d))
            {
                failures.push(format!(
                    "{}: [{}] {}",
                    case.id, diagnostic.code, diagnostic.message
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

// Match a specific diagnostic, not a skipped fixture: all other errors in these
// cases must still fail the test. The decision record explains each limitation.
fn known_error(case: &str, diag: &Diagnostic) -> bool {
    let code = diag.code;
    let message = diag.message.as_str();
    let matches =
        |expected_code, expected_message| (code, message) == (expected_code, expected_message);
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
        if variant("inactive-debug-") {
            return matches("debug-directive", "debug directive remains in the template");
        }
        if variant("include-when-") || variant("include-unless-") {
            return matches("missing-include", "cannot resolve template absent");
        }
        if variant("legacy-component-first-") || variant("legacy-component-slot-") {
            return matches(
                "unknown-component-slot",
                "`<x-box>` has no named slot `heading`",
            ) || matches("unknown-name", "unknown name `heading`");
        }
        if variant("unset-") {
            return matches("unknown-name", "`label` was unset");
        }
        if variant("use-") {
            return matches("unknown-helper", "unknown helper `ops::headline`");
        }
    }
    match case {
        "compiler/legacy-component-first-matching-terminator" | "directives/component-first" => {
            matches(
                "unknown-component-slot",
                "`<x-box>` has no named slot `title`",
            ) || matches("unknown-name", "unknown name `title`")
        }
        "components/bound-names-and-slot-scope" => {
            matches(
                "unknown-component-slot",
                "`<x-example>` has no named slot `comment`",
            ) || matches(
                "unknown-component-slot",
                "`<x-example>` has no named slot `empty`",
            ) || code == "unknown-name"
                && [
                    "unknown name `left_sidebar`",
                    "unknown name `comment`",
                    "unknown name `empty`",
                ]
                .contains(&message)
        }
        "components/class-skips-slots" => {
            matches("unknown-name", "unknown name `label`")
                || matches("unknown-name", "unknown name `component`")
        }
        "components/legacy-slot-forms" => {
            matches(
                "unknown-component-slot",
                "`<x-card>` has no named slot `footer`",
            ) || matches(
                "unknown-component-slot",
                "`<x-card>` has no named slot `heading`",
            ) || code == "unknown-name"
                && [
                    "unknown name `caption`",
                    "unknown name `heading`",
                    "unknown name `footer`",
                ]
                .contains(&message)
        }
        "directives/break-depth" | "directives/continue-depth" => {
            matches("condition-type", "condition must be Bool, found Int")
        }
        "directives/dump-and-dd-in-inactive-branch" => {
            matches("debug-directive", "debug directive remains in the template")
        }
        "directives/each-raw-fallback" => matches("unknown-name", "unknown name `label`"),
        "directives/unset" => matches("unknown-name", "`x` was unset"),
        "directives/use" => matches("unknown-helper", "unknown helper `words::headline`"),
        "examples/h07-dynamic-and-legacy-components" | "spec-by-example/e13-dynamic" => matches(
            "unknown-component-slot",
            "`<x-components.demo-alert>` has no named slot `title`",
        ),
        "formatting/number-locales-and-spelling" => {
            matches(
                "operator-types",
                "Add cannot combine String | Bool and String",
            ) || matches(
                "operator-types",
                "Add cannot combine String | Bool and String | Bool",
            )
        }
        "formatting/php-escaping-and-codecs" => matches(
            "operator-types",
            "Add cannot combine String and String | Bool",
        ),
        "issue-31/prop-echo-branches" => {
            matches("branch-type", "branch types String and Bool differ")
        }
        "issue-31/untyped-props" => {
            matches("branch-type", "branch types String and Int differ")
                || matches(
                    "literal-prop-type",
                    "literal `2rem` cannot be parsed as Int; use a bound attribute for an expression",
                )
        }
        "spec-by-example/e06-strings" => matches("unknown-field", "no field `year` on `Date`"),
        "spec-by-example/e19-inject-use" => {
            matches("unknown-helper", "unknown helper `icon_map::tint`")
        }
        "spec-syntax/05-panel" | "spec-syntax/11-alpine" | "spec-syntax/15-ws" => matches(
            "operator-types",
            "Eq cannot combine Option<String> and String",
        ),
        "spec-syntax/06-header" => {
            matches(
                "operator-types",
                "Eq cannot combine Option<String> and String",
            ) || matches(
                "component-prop-type",
                "`<x-ui.page-header>` prop `crumbs` expects list literal, found list literal",
            ) || matches("index-bounds", "index 0 is out of bounds")
        }
        "whitespace/w06-named-slot-trim-cr"
        | "whitespace/w06-named-slot-trim-crlf"
        | "whitespace/w06-named-slot-trim-lf"
        | "whitespace/w11-slot-adjacency-cr"
        | "whitespace/w11-slot-adjacency-crlf"
        | "whitespace/w11-slot-adjacency-lf" => {
            matches(
                "unknown-component-slot",
                "`<x-tag>` has no named slot `head`",
            ) || matches("unknown-name", "unknown name `head`")
        }
        "wp23/attribute-bag" => matches("migration-todo", "unresolved migration TODO"),
        "wp39/mixed-attribute-keys" => matches(
            "argument-type",
            "expected Option<Text | Html | Bool | List<Any> | Map<Int | String, Any>>, found Slot | Map<Int | String, String | Bool>",
        ),
        _ => false,
    }
}
