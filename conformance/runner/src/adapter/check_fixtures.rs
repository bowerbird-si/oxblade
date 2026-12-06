use std::collections::BTreeMap;

use oxblade::{
    ast::Template,
    check::{
        Checker, ClassComponentCheck, ComponentDefinition, Diagnostic, Resolver, Scope, Signature,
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

/// Checks imported fixture sources with the same application registrations and shape data as rendering.
#[cfg(test)]
pub fn fixture_diagnostics(case: &Case) -> Result<Vec<Diagnostic>, String> {
    diagnostics_with_fixture_config(case, Ok)
}

pub(super) fn diagnostics_with_fixture_config<'case>(
    case: &'case Case,
    configure: impl FnOnce(
        EnvironmentBuilder<CaseLoader<'case>>,
    ) -> Result<EnvironmentBuilder<CaseLoader<'case>>, String>,
) -> Result<Vec<Diagnostic>, String> {
    with_fixture(case, configure, |env, data, _, _| {
        let scope = Scope::from(
            data.iter()
                .map(|(name, value)| (name.clone(), fixture_type(value)))
                .collect::<BTreeMap<_, _>>(),
        );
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
        let prepended_paths = case
            .prepended_views
            .iter()
            .flat_map(|(_, views)| views)
            .filter_map(|view| {
                let path = view.path.to_str()?.strip_suffix(".blade.html")?;
                Some(path.replace('/', "."))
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
        .chain(prepended_paths)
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
        Ok(checker
            .check_all_views([], [("template", &resolver.views["template"])])
            .diagnostics)
    })
}
