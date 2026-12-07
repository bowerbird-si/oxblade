//! PHP CST parsing and expression translation.

use std::collections::{BTreeMap, BTreeSet};

use heck::ToSnakeCase;
use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_span::HasSpan;
use mago_syntax::{cst::*, parser::parse_file_content};
use serde::Deserialize;

use crate::renames::{Preset, Renames};

#[derive(Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) helpers: BTreeMap<String, String>,
    pub(crate) shared: BTreeMap<String, String>,
    pub(crate) classes: BTreeMap<String, String>,
    pub(crate) models: BTreeMap<String, String>,
    pub(crate) types: BTreeMap<String, Ty>,
    pub(crate) preset: Option<Preset>,
    pub(crate) extensions: Extensions,
    #[serde(skip)]
    pub(crate) view_bindings: crate::object_sources::ViewBindings,
}

#[derive(Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Extensions {
    pub(crate) directives: BTreeSet<String>,
    pub(crate) conditions: BTreeSet<String>,
    pub(crate) include_aliases: BTreeSet<String>,
    /// Block directives whose body a package stores in a callable value, by opener. The
    /// closer is `end` followed by the opener.
    pub(crate) closures: BTreeSet<String>,
    pub(crate) rename: Renames,
}

impl Config {
    pub(crate) fn resolve(mut self, preset: Option<Preset>) -> std::result::Result<Self, String> {
        let configured_preset = self.preset.take();
        if let Some(preset) = preset.or(configured_preset) {
            let mut renames = preset.renames();
            renames
                .tag_namespaces
                .append(&mut self.extensions.rename.tag_namespaces);
            renames
                .directives
                .append(&mut self.extensions.rename.directives);
            self.extensions.rename = renames;
        }
        self.extensions.rename.validate()?;
        Ok(self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Ty {
    Unknown,
    Bool,
    Int,
    Float,
    String,
    List,
    Map,
    /// A PHP array whose keys may no longer be consecutive.
    #[serde(skip)]
    Array,
    Collection,
    None,
    Html,
    Attributes,
    Date,
    Callable,
    /// The target of a registered closure directive. Its calls return trusted HTML.
    #[serde(skip)]
    TemplateClosure,
    #[serde(skip)]
    OptionalBool,
    #[serde(skip)]
    OptionalFloat,
    #[serde(skip)]
    OptionalCollection,
    #[serde(skip)]
    GroupedCollection(usize),
    #[serde(skip)]
    OptionalGroupedCollection(usize),
    /// At least one alternative is grouped, but there is no shared group depth.
    #[serde(skip)]
    UnprovenGroupedCollection,
    #[serde(skip)]
    PhpValue,
    /// A PHP number whose runtime representation may be int or float.
    #[serde(skip)]
    Number,
}

impl Ty {
    /// Return the oxblade scalar type name used in component declarations.
    pub(crate) fn prop_annotation(self) -> Option<&'static str> {
        match self {
            Self::Bool => Some("bool"),
            Self::Int => Some("i64"),
            Self::Float => Some("f64"),
            Self::String => Some("String"),
            _ => None,
        }
    }

    /// Keep PHP echo formatting when a scalar prop also has a null default.
    pub(crate) fn nullable(self) -> Self {
        match self {
            Self::Bool => Self::OptionalBool,
            Self::Float => Self::OptionalFloat,
            Self::Collection | Self::OptionalCollection => Self::OptionalCollection,
            Self::GroupedCollection(depth) | Self::OptionalGroupedCollection(depth) => {
                Self::OptionalGroupedCollection(depth)
            }
            Self::UnprovenGroupedCollection => self,
            _ => Self::Unknown,
        }
    }

    /// Identify types that the renderer can use as collections.
    pub(crate) fn is_collection(self) -> bool {
        matches!(
            self,
            Self::List | Self::Map | Self::Array | Self::Collection | Self::GroupedCollection(_)
        )
    }

    pub(crate) fn is_php_collection(self) -> bool {
        matches!(
            self,
            Self::Collection
                | Self::OptionalCollection
                | Self::GroupedCollection(_)
                | Self::OptionalGroupedCollection(_)
        )
    }

    pub(crate) fn may_be_php_collection(self) -> bool {
        self.is_php_collection()
            || matches!(
                self,
                Self::Unknown | Self::PhpValue | Self::UnprovenGroupedCollection
            )
    }

    pub(crate) fn group_depth(self) -> usize {
        match self {
            Self::GroupedCollection(depth) | Self::OptionalGroupedCollection(depth) => depth,
            _ => 0,
        }
    }

    pub(crate) fn group_item(self) -> Option<Self> {
        match self.group_depth() {
            0 => None,
            1 => Some(Self::Collection),
            depth => Some(Self::GroupedCollection(depth - 1)),
        }
    }

    pub(crate) fn required_collection(self) -> Self {
        match self {
            Self::OptionalCollection => Self::Collection,
            Self::OptionalGroupedCollection(depth) => Self::GroupedCollection(depth),
            _ => self,
        }
    }

    /// Identify a numeric value without promising one Rust numeric representation.
    pub(crate) fn is_numeric(self) -> bool {
        matches!(self, Self::Int | Self::Float | Self::Number)
    }

    pub(crate) fn needs_php_number(self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::PhpValue | Self::Number | Self::String
        )
    }

    /// Check whether equality is identical under Rust and PHP's loose comparison.
    pub(crate) fn same_scalar_equality(self, other: Self) -> bool {
        self == other && matches!(self, Self::Bool | Self::Int | Self::Float | Self::None)
    }
}

pub(crate) struct Issue(pub(crate) &'static str, pub(crate) &'static str);
pub(crate) type Result<T> = std::result::Result<T, Issue>;
/// Validate paths in generated code, skipping quoted literals.
fn check_php_calls(code: &str, wp72: bool) -> Result<()> {
    let source = code.as_bytes();
    let mut at = 0;
    while let Some(&next) = source.get(at) {
        if matches!(next, b'\'' | b'"') {
            at += 1;
            while let Some(&byte) = source.get(at) {
                at += 1;
                if byte == next {
                    break;
                }
                if byte == b'\\' {
                    at += 1;
                }
            }
        } else if source[at..].starts_with(b"php::")
            && (at == 0 || !php_word(source[at - 1]) && source[at - 1] != b':')
        {
            let end = at
                + 5
                + source[at + 5..]
                    .iter()
                    .take_while(|&&byte| php_word(byte))
                    .count();
            let open = source[end..]
                .iter()
                .find(|byte| !byte.is_ascii_whitespace());
            let function = &code[at..end];
            if open == Some(&b'(')
                && (!oxblade::library::has_php_function(function)
                    || !wp72
                        && matches!(
                            function,
                            "php::inc"
                                | "php::dec"
                                | "php::array_set"
                                | "php::array_append"
                                | "php::data_get"
                                | "php::destructure_get"
                                | "php::array_reverse"
                        ))
            {
                return Err(Issue(
                    "php-function",
                    "map the PHP call in [helpers] or pass its result from the view model. The oxblade runtime does not provide this function",
                ));
            }
            at = end;
        } else {
            at += 1;
        }
    }
    Ok(())
}

fn php_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Generic remediation for unsupported PHP syntax.
pub(crate) const UNSUPPORTED: Issue = Issue(
    "php-raw",
    "rewrite this construct in oxblade or provide its result from the view model. The converter cannot preserve this PHP syntax",
);
/// Remediation for I/O and PHP output that belong outside the template.
pub(crate) const IO: Issue = Issue(
    "io",
    "move the query, side effect or output into application code and pass its result to the view. Templates cannot execute it safely",
);
pub(crate) const UNPROVEN_GROUP: Issue = Issue(
    "collection-method",
    "select or iterate the groups in the view model. The converter cannot prove that each item is a PHP collection",
);
pub(crate) const COLLECTION_OBJECT: Issue = Issue(
    "collection-method",
    "test the PHP collection type or object identity in the view model. Oxblade represents collections as lists or maps",
);
/// Remediation for callbacks whose bindings cannot be preserved.
pub(crate) const CLOSURE: Issue = Issue(
    "closure",
    "rewrite the callback as a single expression without references or port it to a helper. Oxblade closures cannot preserve these PHP bindings",
);
/// Remediation for dynamic `@include*` data expressions whose keys cannot be normalized statically.
pub(crate) const INCLUDE_DATA_DYNAMIC: Issue = Issue(
    "include-data",
    "pass a literal map with static keys to the included view. Runtime include data keys cannot be normalized to match child snake_case variables",
);
/// Remediation for `@include*` data maps whose keys collide after `snake_case` normalization.
pub(crate) const INCLUDE_DATA_COLLISION: Issue = Issue(
    "include-data",
    "rename colliding keys in the include data map. Multiple keys normalize to the same snake_case variable name",
);
/// Remediation for `@include*` or `@each` variable keys that are not valid identifiers.
pub(crate) const INCLUDE_DATA_INVALID_KEY: Issue = Issue(
    "include-data",
    "use valid PHP identifier keys for view bindings. Keys that are not valid identifiers cannot bind to child template variables",
);

/// Positive provenance for PHP writes. An opaque expression has no proof,
/// even if its lowered Rust representation is a list, map, or string.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WriteShape {
    pub(crate) array_or_empty: bool,
    pub(crate) plain_value: bool,
    plain_children: bool,
    pub(crate) non_ascii: bool,
    pub(crate) from_offset: bool,
    /// May still be a PHP object supplied by another template.
    pub(crate) caller: bool,
    pub(crate) caller_items: bool,
    fields: BTreeMap<Option<String>, Self>,
}

impl WriteShape {
    pub(crate) fn new(ty: Ty) -> Self {
        let scalar = matches!(
            ty,
            Ty::Bool
                | Ty::Int
                | Ty::Float
                | Ty::Number
                | Ty::OptionalBool
                | Ty::OptionalFloat
                | Ty::None
        );
        Self {
            array_or_empty: matches!(ty, Ty::List | Ty::Map | Ty::Array | Ty::None),
            plain_value: scalar,
            plain_children: scalar,
            non_ascii: ty == Ty::String,
            ..Self::default()
        }
    }

    pub(crate) fn plain() -> Self {
        Self {
            plain_value: true,
            plain_children: true,
            ..Self::default()
        }
    }

    pub(crate) fn caller() -> Self {
        Self {
            caller: true,
            caller_items: true,
            ..Self::plain()
        }
    }

    pub(crate) fn unknown_projection(&self) -> Self {
        let mut item = self.member(None);
        item.caller |= self.caller;
        item.from_offset = true;
        item
    }

    pub(crate) fn array_with_unknown_items() -> Self {
        Self {
            array_or_empty: true,
            plain_value: true,
            ..Self::default()
        }
    }

    pub(crate) fn is_plain(&self) -> bool {
        self.plain_value && self.plain_children && self.fields.values().all(Self::is_plain)
    }

    /// Unlike write ownership, a new value conversion must rule out
    /// caller-owned handles anywhere in the value it can expose.
    pub(crate) fn proven_plain(&self) -> bool {
        self.is_plain() && !self.has_hazard(|shape| shape.caller || shape.caller_items)
    }

    pub(crate) fn with_collection_members(mut self, source: &Self) -> Self {
        self.plain_children = source.plain_value && source.plain_children;
        self.caller_items = source.caller || source.caller_items;
        self.fields.clone_from(&source.fields);
        self
    }

    fn implicit_child(&self) -> Self {
        Self {
            plain_value: self.plain_children,
            plain_children: self.plain_children,
            caller: self.caller || self.caller_items,
            caller_items: self.caller || self.caller_items,
            non_ascii: self.non_ascii,
            ..Self::default()
        }
    }

    pub(crate) fn join(&self, other: &Self) -> Self {
        let left_missing = self.implicit_child();
        let right_missing = other.implicit_child();
        let fields = self
            .fields
            .keys()
            .chain(other.fields.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|key| {
                (
                    key.clone(),
                    self.fields
                        .get(key)
                        .unwrap_or(&left_missing)
                        .join(other.fields.get(key).unwrap_or(&right_missing)),
                )
            })
            .collect();
        Self {
            array_or_empty: self.array_or_empty && other.array_or_empty,
            plain_value: self.plain_value && other.plain_value,
            plain_children: self.plain_children && other.plain_children,
            non_ascii: self.non_ascii || other.non_ascii,
            from_offset: self.from_offset || other.from_offset,
            caller: self.caller || other.caller,
            caller_items: self.caller_items || other.caller_items,
            fields,
        }
    }

    pub(crate) fn member(&self, key: Option<&str>) -> Self {
        if let Some(key) = key {
            let exact = self
                .fields
                .get(&Some(key.to_owned()))
                .cloned()
                .unwrap_or_else(|| self.implicit_child());
            return self
                .fields
                .get(&None)
                .map_or_else(|| exact.clone(), |wild| exact.join(wild));
        }
        let mut found = self
            .fields
            .values()
            .fold(self.implicit_child(), |a, b| a.join(b));
        found.array_or_empty = false;
        found
    }

    pub(crate) fn project(&self, keys: &[String]) -> Self {
        let mut shape = keys
            .iter()
            .fold(self.clone(), |shape, key| shape.member(Some(key)));
        shape.from_offset = true;
        shape
    }

    fn bounded(mut self, depth: usize) -> Self {
        // Loop-carried arrays can embed themselves indefinitely. At the
        // depth limit retain hazards, never a proof for a discarded child.
        if depth == 0 {
            self.plain_children &= self.fields.values().all(Self::is_plain);
            self.non_ascii |= self.has_hazard(|shape| shape.non_ascii);
            self.caller_items |= self.has_hazard(|shape| shape.caller || shape.caller_items);
            self.fields.clear();
        } else {
            self.fields = self
                .fields
                .into_iter()
                .map(|(key, child)| (key, child.bounded(depth - 1)))
                .collect();
        }
        self
    }

    fn has_hazard(&self, test: impl Fn(&Self) -> bool + Copy) -> bool {
        test(self) || self.fields.values().any(|child| child.has_hazard(test))
    }

    pub(crate) fn set_member(&mut self, key: Option<String>, shape: Self) {
        let shape = shape.bounded(3);
        if key.is_none()
            && let Some(prior) = self.fields.get(&key)
        {
            self.fields.insert(key, prior.join(&shape));
            return;
        }
        self.fields.insert(key, shape);
    }

    pub(crate) fn may_have_integer_keys(&self) -> bool {
        !self.array_or_empty
            || self.fields.is_empty()
            || self.fields.keys().any(|key| {
                key.as_deref()
                    .is_none_or(|key| canonical_integer_key(key).is_some())
            })
    }

    pub(crate) fn write(&mut self, path: &[Option<String>], value: Self) {
        if let Some((key, rest)) = path.split_first() {
            let mut child = self.member(key.as_deref());
            child.write(rest, value);
            self.set_member(key.clone(), child);
        } else {
            *self = value;
        }
    }
}

pub(crate) fn write_key(expression: &Expression<'_>, value: &Value) -> Option<String> {
    literal_string(ungroup(expression))
        .map(str::to_owned)
        .or_else(|| {
            (value.ty == Ty::Int)
                .then(|| value.code.parse::<i64>().ok().map(|n| n.to_string()))
                .flatten()
        })
}

pub(crate) struct Value {
    pub(crate) code: String,
    pub(crate) ty: Ty,
    precedence: u8,
    collection_echo: Option<String>,
    collection_input: Option<String>,
    pub(crate) collection_items: Ty,
    pub(crate) write_shape: WriteShape,
}

impl Value {
    pub(crate) fn new(code: impl Into<String>, ty: Ty) -> Self {
        Self {
            code: code.into(),
            ty,
            precedence: 100,
            collection_echo: None,
            collection_input: None,
            collection_items: Ty::Unknown,
            write_shape: WriteShape::new(ty),
        }
    }

    pub(crate) fn with_write_shape(mut self, mut shape: WriteShape) -> Self {
        if self.may_be_collection_object() {
            // Knowing every member says nothing about the identity or
            // truthiness of the PHP collection that owns them.
            shape.plain_value = false;
            shape.array_or_empty = false;
        }
        self.write_shape = shape;
        self
    }

    pub(crate) fn prove_plain(mut self) -> Self {
        self.write_shape.plain_value = true;
        self.write_shape.plain_children = true;
        self
    }

    /// Construct a Laravel collection without dropping item type and helper mappings.
    pub(crate) fn collect(input: &Self) -> Self {
        let code = if input.ty.is_collection() {
            input.wrap(90)
        } else {
            format!("collect({})", input.code)
        };
        let ty = if input.ty.group_depth() == 0 {
            Ty::Collection
        } else {
            Ty::GroupedCollection(input.ty.group_depth())
        };
        let mut collection = Self::new(code, ty);
        collection.collection_input = Some(input.collection_path().to_owned());
        collection.write_shape = collection
            .write_shape
            .with_collection_members(&input.write_shape);
        collection
    }

    pub(crate) fn with_collection_items(mut self, item_type: Ty) -> Self {
        self.collection_items = item_type;
        self
    }

    pub(crate) fn with_collection_path(mut self, input: &Self) -> Self {
        self.collection_input = Some(input.collection_path().to_owned());
        self
    }

    /// The original input path used for collection item mappings in the migration config.
    pub(crate) fn collection_path(&self) -> &str {
        self.collection_input.as_deref().unwrap_or(&self.code)
    }

    pub(crate) fn at(mut self, precedence: u8) -> Self {
        self.precedence = precedence;
        self
    }

    pub(crate) fn wrap(&self, minimum: u8) -> String {
        if self.precedence < minimum {
            format!("({})", self.code)
        } else {
            self.code.clone()
        }
    }

    pub(crate) fn echoes_collection(&self) -> bool {
        self.ty.is_php_collection() || self.collection_echo.is_some()
    }

    pub(crate) fn may_be_collection_object(&self) -> bool {
        self.echoes_collection() || self.ty == Ty::UnprovenGroupedCollection
    }

    pub(crate) fn echo(self) -> String {
        if let Some(echo) = self.collection_echo {
            return echo;
        }
        match self.ty {
            Ty::Bool
            | Ty::Float
            | Ty::OptionalBool
            | Ty::OptionalFloat
            | Ty::PhpValue
            | Ty::Number
            | Ty::Unknown => {
                format!("php::echo({})", self.code)
            }
            Ty::Collection | Ty::GroupedCollection(_) => format!("php::json_encode({})", self.code),
            Ty::OptionalCollection | Ty::OptionalGroupedCollection(_) => self.branch_echo(true),
            _ => self.code,
        }
    }

    fn branch_echo(&self, coalescing: bool) -> String {
        if let Some(echo) = &self.collection_echo {
            return if coalescing {
                format!("({echo})")
            } else {
                echo.clone()
            };
        }
        let formatter = match self.ty {
            ty if ty.is_php_collection() => "php::json_encode",
            Ty::Bool
            | Ty::Float
            | Ty::OptionalBool
            | Ty::OptionalFloat
            | Ty::PhpValue
            | Ty::Number
            | Ty::List
            | Ty::Map
            | Ty::Unknown => "php::echo",
            _ => return self.wrap(if coalescing { 21 } else { 0 }),
        };
        let nullable = matches!(
            self.ty,
            Ty::Unknown
                | Ty::PhpValue
                | Ty::OptionalBool
                | Ty::OptionalFloat
                | Ty::OptionalCollection
                | Ty::OptionalGroupedCollection(_)
        );
        if coalescing || nullable {
            let code = if coalescing {
                format!("{} ?? None", self.wrap(21))
            } else {
                self.code.clone()
            };
            format!(
                "(|_oxblade_value| if isset(_oxblade_value) {{ {formatter}(_oxblade_value) }})({code})"
            )
        } else {
            format!("{formatter}({})", self.code)
        }
    }
}

#[derive(Default)]
pub(crate) struct BindingWidening {
    pub(crate) flexible: BTreeSet<String>,
    pub(crate) loops: BTreeMap<usize, BTreeMap<String, Ty>>,
    pub(crate) loop_slots: BTreeMap<usize, BTreeSet<String>>,
    pub(crate) loop_shapes: BTreeMap<usize, BTreeMap<String, WriteShape>>,
    pub(crate) revision: usize,
    pub(crate) hoisted: BTreeSet<String>,
    pub(crate) legacy_for: BTreeSet<usize>,
    pub(crate) legacy_escapes: BTreeSet<String>,
}

pub(crate) struct Translator<'a> {
    pub(crate) object_bearing: bool,
    pub(crate) config: &'a Config,
    pub(crate) variables: BTreeMap<String, Ty>,
    pub(crate) write_shapes: BTreeMap<String, WriteShape>,
    // v0.3.3 bound loop and destructured patterns immutably, even when
    // the same name was used by an earlier mutable local.
    pub(crate) legacy_patterns: BTreeSet<String>,
    pub(crate) reachable: bool,
    pub(crate) locals: BTreeSet<String>,
    pub(crate) escaped: BTreeSet<String>,
    pub(crate) unset: BTreeSet<String>,
    pub(crate) shadowed: BTreeSet<String>,
    pub(crate) loop_header: crate::statements::LoopHeader,
    pub(crate) controls: Vec<crate::flow::Control>,
    pub(crate) outer_for_counters: Vec<(usize, String)>,
    pub(crate) php_entry_shapes: BTreeMap<String, WriteShape>,
    pub(crate) blade_jumps: Option<crate::flow::BladeJumps>,
    pub(crate) warnings: BTreeSet<String>,
    pub(crate) findings: crate::analysis::Findings,
    pub(crate) line: usize,
    pub(crate) mutable: BTreeSet<String>,
    pub(crate) widening: std::rc::Rc<std::cell::RefCell<BindingWidening>>,
    pub(crate) aliases: BTreeMap<String, String>,
    pub(crate) declared: BTreeSet<String>,
    pub(crate) mutable_locals: BTreeSet<String>,
    pub(crate) literal_strings: BTreeMap<String, String>,
    pub(crate) nested_scope: bool,
    pub(crate) source: &'a str,
    pub(crate) origin: usize,
}

pub(crate) fn parse<T>(source: &str, run: impl FnOnce(&[Statement<'_>]) -> Result<T>) -> Result<T> {
    let arena = LocalArena::new();
    let program = parse_file_content(&arena, FileId::new(b"blade.php"), source.as_bytes());
    if !program.errors.is_empty() {
        return Err(Issue(
            "php-raw",
            "check the fragment syntax and rewrite it manually if PHP accepts it. The static parser could not read it",
        ));
    }
    run(program.statements.as_slice())
}

pub(crate) fn name(raw: &str) -> String {
    raw.trim_start_matches('$').to_snake_case()
}

pub(crate) fn string(value: &str, quote: char) -> String {
    let mut output = String::new();
    output.push(quote);
    for ch in value.chars() {
        match ch {
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\0' => output.push_str("\\0"),
            '\\' => output.push_str("\\\\"),
            c if c == quote => {
                output.push('\\');
                output.push(c);
            }
            c => output.push(c),
        }
    }
    output.push(quote);
    output
}

pub(crate) fn bytes(input: &[u8]) -> Result<&str> {
    std::str::from_utf8(input).map_err(|_| Issue("php-raw", "choose a UTF-8 encoding for this PHP byte string or convert it before rendering. Template strings require UTF-8"))
}

pub(crate) fn literal_string<'a>(e: &Expression<'a>) -> Option<&'a str> {
    if let Expression::Literal(Literal::String(s)) = e {
        return s.value.and_then(|v| std::str::from_utf8(v).ok());
    }
    None
}

/// Return the arity of an inline PHP callback when its declaration is available.
pub(crate) fn closure_arity(mut expression: &Expression<'_>) -> Option<usize> {
    while let Expression::Parenthesized(p) = expression {
        expression = p.expression;
    }
    match expression {
        Expression::ArrowFunction(f) => Some(f.parameter_list.parameters.len()),
        Expression::Closure(f) => Some(f.parameter_list.parameters.len()),
        _ => None,
    }
}

/// Infer the element type of an inline array only when all values are scalar literals of one kind.
pub(crate) fn literal_items(mut expression: &Expression<'_>) -> Ty {
    while let Expression::Parenthesized(p) = expression {
        expression = p.expression;
    }
    let elements = match expression {
        Expression::Array(a) => &a.elements,
        Expression::LegacyArray(a) => &a.elements,
        _ => return Ty::Unknown,
    };
    let value_type = |element: &ArrayElement<'_>| {
        let value = match element {
            ArrayElement::Value(v) => v.value,
            ArrayElement::KeyValue(kv) => kv.value,
            _ => return Ty::Unknown,
        };
        match value {
            Expression::Literal(Literal::False(_) | Literal::True(_)) => Ty::Bool,
            Expression::Literal(Literal::Float(_)) => Ty::Float,
            Expression::Literal(Literal::Integer(_)) => Ty::Int,
            Expression::Literal(Literal::String(_)) => Ty::String,
            _ => Ty::Unknown,
        }
    };
    let Some(first) = elements.first().map(value_type) else {
        return Ty::Unknown;
    };
    if elements.iter().all(|element| value_type(element) == first) {
        first
    } else {
        Ty::Unknown
    }
}

pub(crate) fn direct<'a>(e: &Expression<'a>) -> Option<&'a str> {
    if let Expression::Variable(Variable::Direct(v)) = e {
        return std::str::from_utf8(v.name).ok();
    }
    None
}

impl<'a> Translator<'a> {
    pub(crate) fn new(config: &'a Config, object_bearing: bool) -> Self {
        Self {
            object_bearing,
            config,
            variables: config.types.clone(),
            write_shapes: BTreeMap::new(),
            legacy_patterns: BTreeSet::new(),
            reachable: true,
            locals: BTreeSet::new(),
            escaped: BTreeSet::new(),
            unset: BTreeSet::new(),
            shadowed: BTreeSet::new(),
            loop_header: Default::default(),
            controls: Vec::new(),
            outer_for_counters: Vec::new(),
            php_entry_shapes: BTreeMap::new(),
            blade_jumps: None,
            warnings: BTreeSet::new(),
            findings: crate::analysis::Findings::default(),
            line: 1,
            mutable: BTreeSet::new(),
            widening: Default::default(),
            aliases: BTreeMap::new(),
            declared: BTreeSet::new(),
            mutable_locals: BTreeSet::new(),
            literal_strings: BTreeMap::new(),
            nested_scope: false,
            source: "",
            origin: 0,
        }
    }

    /// Enable WP72's new lowerings only when the classifier found no object sources.
    pub(crate) fn wp72(&self) -> bool {
        !self.object_bearing
    }

    pub(crate) fn check_php_calls(&self, code: &str) -> Result<()> {
        check_php_calls(code, self.wp72())
    }

    pub(crate) fn raw(&self, node: &impl HasSpan) -> &'a str {
        let span = node.span();
        self.source
            .get(span.start.offset as usize..span.end.offset as usize)
            .unwrap_or("")
    }

    pub(crate) fn mapped<'b>(map: &'b BTreeMap<String, String>, key: &str) -> Option<&'b str> {
        map.get(key)
            .or_else(|| map.get(key.trim_start_matches('\\')))
            .or_else(|| map.get(&format!("\\{key}")))
            .map(String::as_str)
    }

    pub(crate) fn class(&self, raw: &str) -> String {
        if raw.starts_with('\\') {
            return raw.to_owned();
        }
        let (head, suffix) = raw
            .split_once('\\')
            .map_or((raw, ""), |(head, suffix)| (head, suffix));
        match self.aliases.get(&head.to_ascii_lowercase()) {
            Some(class) if suffix.is_empty() => class.clone(),
            Some(class) => format!("{class}\\{suffix}"),
            None => raw.to_owned(),
        }
    }

    pub(crate) fn import(&mut self, class: &str, alias: Option<&str>) -> Result<Option<String>> {
        let leaf = class
            .trim_start_matches('\\')
            .rsplit('\\')
            .next()
            .unwrap_or(class);
        let binding = alias.unwrap_or(leaf);
        let path = Self::mapped(&self.config.classes, class);
        if path.is_none() && !is_builtin_class(class) {
            return Err(Issue(
                "static-call",
                "add the imported PHP class to [classes]. Oxblade imports need a Rust path",
            ));
        }
        self.aliases
            .insert(binding.to_ascii_lowercase(), class.to_owned());
        Ok(path.map(|p| {
            if let Some(alias) = alias {
                format!("{p} as {alias}")
            } else {
                p.to_owned()
            }
        }))
    }

    pub(crate) fn warn(&mut self, message: impl Into<String>) {
        self.warnings.insert(message.into());
    }

    pub(crate) fn truth(&mut self, value: Value) -> String {
        match value.ty {
            Ty::Bool => value.code,
            Ty::Int => format!("{} != 0", value.wrap(41)),
            Ty::Float => format!("{} != 0.0", value.wrap(41)),
            Ty::List | Ty::Map => format!("filled({})", value.code),
            Ty::Collection | Ty::GroupedCollection(_) => format!("(|_| true)({})", value.code),
            Ty::OptionalCollection | Ty::OptionalGroupedCollection(_) => {
                format!("isset({})", value.code)
            }
            Ty::None if value.code == "None" => "false".into(),
            ty => {
                if ty == Ty::Unknown {
                    self.warn(format!(
                        "Declare the type of {} in [types] if known. This condition uses PHP truthiness.",
                        value.code
                    ));
                }
                format!("php::boolval({})", value.code)
            }
        }
    }

    pub(crate) fn local_slot(key: &str) -> String {
        format!("_oxblade_local_{key}")
    }

    pub(crate) fn uses_local_slot(&self, key: &str) -> bool {
        let widening = self.widening.borrow();
        !self.shadowed.contains(key)
            && widening.hoisted.contains(key)
            && !widening.legacy_escapes.contains(key)
    }

    pub(crate) fn store_local(&self, key: &str, rhs: &str) -> String {
        if self.uses_local_slot(key) {
            format!("{} = [{rhs}]", Self::local_slot(key))
        } else {
            format!("{key} = {rhs}")
        }
    }

    pub(crate) fn binding_type(&self, key: &str) -> Ty {
        self.variables.get(key).copied().unwrap_or(match key {
            "attributes" => Ty::Attributes,
            "slot" => Ty::Html,
            _ => Ty::Unknown,
        })
    }

    pub(crate) fn binding_shape(&self, key: &str) -> WriteShape {
        if self.uses_local_slot(key) && self.locals.contains(key) && self.unset.contains(key) {
            let shape = self.write_shapes.get(key).cloned().unwrap_or_default();
            return shape.join(&WriteShape::caller());
        }
        let ty = self.binding_type(key);
        self.write_shapes.get(key).cloned().unwrap_or_else(|| {
            let mut shape = WriteShape::new(ty);
            if !self.shadowed.contains(key)
                && (!self.declared.contains(key)
                    || self.unset.contains(key) && !self.locals.contains(key))
            {
                if !ty.is_php_collection() {
                    shape.plain_value = true;
                    shape.plain_children = true;
                }
                let scalar = matches!(
                    ty,
                    Ty::Bool
                        | Ty::Int
                        | Ty::Float
                        | Ty::Number
                        | Ty::OptionalBool
                        | Ty::OptionalFloat
                        | Ty::String
                );
                shape.caller = !scalar && !shape.array_or_empty;
                shape.caller_items = !scalar && ty != Ty::None;
            }
            shape
        })
    }

    pub(crate) fn local_value(&mut self, key: String, quiet: bool) -> Result<Value> {
        if key.is_empty() {
            return Err(UNSUPPORTED);
        }
        if self.reachable
            && self.escaped.contains(&key)
            && !self.declared.contains(&key)
            && !self.shadowed.contains(&key)
        {
            let mut widening = self.widening.borrow_mut();
            if widening.hoisted.insert(key.clone()) {
                widening.revision += 1;
            }
        }
        let ty = self.binding_type(&key);
        let shape = self.binding_shape(&key);
        if self.uses_local_slot(&key) && self.locals.contains(&key) {
            let slot = Self::local_slot(&key);
            if self.unset.contains(&key) {
                // A zero-element slot has never been assigned. A one-element
                // slot can contain PHP null without falling back to the view.
                let fallback = if quiet { format!("{key} ?? None") } else { key };
                return Ok(Value::new(
                    format!("(if {slot}.is_empty() {{ {fallback} }} else {{ {slot}[0] }})"),
                    Ty::PhpValue,
                )
                .with_write_shape(shape));
            }
            return Ok(Value::new(format!("{slot}[0]"), ty).with_write_shape(shape));
        }
        Ok(Value::new(key, ty).with_write_shape(shape))
    }

    pub(crate) fn expr(&mut self, e: &Expression<'_>) -> Result<Value> {
        if let Some(shared) = Self::mapped(&self.config.shared, self.raw(e)) {
            return Ok(Value::new(
                shared,
                self.variables.get(shared).copied().unwrap_or(Ty::Unknown),
            ));
        }
        match e {
            Expression::Variable(Variable::Direct(v)) => {
                self.local_value(name(bytes(v.name)?), false)
            }
            Expression::Literal(l) => self.literal(l),
            Expression::CompositeString(s) => self.interpolate(s),
            Expression::Parenthesized(p) => self.expr(p.expression),
            Expression::Binary(b) => self.binary(b, false),
            Expression::UnaryPrefix(u) => self.unary(u),
            Expression::Conditional(c) => self.ternary(c),
            Expression::Array(a) => self.array(a.elements.iter(), false),
            Expression::LegacyArray(a) => self.array(a.elements.iter(), false),
            Expression::ArrayAccess(a) => self.offset(a, "offset_get"),
            Expression::Access(Access::Property(p)) => self.field(p.object, &p.property, "."),
            Expression::Access(Access::NullSafeProperty(p)) => {
                self.field(p.object, &p.property, "?.")
            }
            Expression::Access(Access::ClassConstant(c)) => {
                let key = self.raw(c);
                if let Some(mapped) = Self::mapped(&self.config.helpers, key) {
                    return Ok(Value::new(mapped, Ty::Unknown));
                }
                let class = self.class(self.raw(c.class));
                let constant = self.raw(&c.constant);
                if let Some(mapped) =
                    Self::mapped(&self.config.helpers, &format!("{class}::{constant}"))
                {
                    return Ok(Value::new(mapped, Ty::Unknown));
                }
                if !constant.eq_ignore_ascii_case("class")
                    && let Some(mapped) = Self::mapped(&self.config.classes, &class)
                {
                    return Ok(Value::new(format!("{mapped}::{constant}"), Ty::Unknown));
                }
                Err(Issue(
                    "static-call",
                    "map a fixed class constant in [helpers] or pass the resolved value from the view model. Rust cannot resolve PHP class strings at render time",
                ))
            }
            Expression::Call(c) => self.call(c),
            Expression::Construct(Construct::Isset(i)) => {
                let args = i
                    .values
                    .iter()
                    .map(|e| self.isset(e))
                    .collect::<Result<Vec<_>>>()?;
                Ok(
                    Value::new(args.join(" && "), Ty::Bool).at(if args.len() == 1 {
                        100
                    } else {
                        35
                    }),
                )
            }
            Expression::Construct(Construct::Empty(e)) => {
                if let Expression::ArrayAccess(a) = ungroup(e.value) {
                    return self.offset(a, "offset_empty");
                }
                let value = self.optional_expr(e.value)?;
                let condition = if value.ty.is_php_collection() {
                    format!("!({})", self.truth(value))
                } else if matches!(value.ty, Ty::List | Ty::Map) {
                    format!("blank({} ?? None)", value.code)
                } else {
                    if value.ty == Ty::Unknown {
                        self.warn(format!(
                            "Declare the type of {} in [types] if known. This expression uses PHP empty semantics.",
                            value.code
                        ));
                    }
                    format!("!php::boolval({} ?? None)", value.code)
                };
                Ok(Value::new(condition, Ty::Bool).at(80))
            }
            Expression::Construct(_) => Err(IO),
            Expression::Match(m) => self.match_expr(m),
            Expression::ArrowFunction(f) => {
                if f.ampersand.is_some() {
                    return Err(CLOSURE);
                }
                self.closure(&f.parameter_list, f.expression)
            }
            Expression::Closure(f) => {
                if f.ampersand.is_some()
                    || f.use_clause
                        .as_ref()
                        .is_some_and(|c| c.variables.iter().any(|v| v.ampersand.is_some()))
                {
                    return Err(CLOSURE);
                }
                let [Statement::Return(ret)] = f.body.statements.as_slice() else {
                    return Err(CLOSURE);
                };
                self.closure(&f.parameter_list, ret.value.ok_or(CLOSURE)?)
            }
            Expression::Instantiation(_) | Expression::AnonymousClass(_) => Err(Issue(
                "php-raw",
                "port the constructor to a helper or pass its result from the view model. Templates cannot instantiate a PHP class",
            )),
            _ => Err(UNSUPPORTED),
        }
    }

    pub(crate) fn typed(&self, code: String, fallback: Ty) -> Value {
        let ty = self.variables.get(&code).copied().unwrap_or(fallback);
        Value::new(code, ty)
    }

    /// Look up the declared type of a field projected from a collection.
    pub(crate) fn item_type(&self, collection: &Value, field: &str) -> Ty {
        let field = field.split('.').map(name).collect::<Vec<_>>().join(".");
        let suffix = if field.is_empty() {
            String::new()
        } else {
            format!(".{field}")
        };
        self.variables
            .get(&format!("{}[]{suffix}", collection.collection_path()))
            .copied()
            .unwrap_or(Ty::Unknown)
    }

    /// Rebase collection element or key type hints onto a local binding.
    pub(crate) fn bind_path(&mut self, local: &str, path: &str) {
        let hints = self
            .variables
            .iter()
            .filter_map(|(key, ty)| {
                let suffix = key
                    .strip_prefix(path)
                    .filter(|suffix| suffix.is_empty() || suffix.starts_with(['.', '[']))?;
                Some((format!("{local}{suffix}"), *ty))
            })
            .collect::<Vec<_>>();
        self.variables.retain(|key, _| {
            key.strip_prefix(local)
                .is_none_or(|suffix| !suffix.is_empty() && !suffix.starts_with(['.', '[']))
        });
        self.variables.extend(hints);
    }

    /// Pick a generated variable that cannot shadow a normalized PHP variable.
    pub(crate) fn fresh_binding(&self, prefix: &str) -> String {
        let mut candidate = prefix.to_owned();
        while self.source.contains(candidate.trim_start_matches('_'))
            || self.variables.contains_key(&candidate)
        {
            candidate.push('_');
        }
        candidate
    }

    fn literal(&self, l: &Literal<'_>) -> Result<Value> {
        let value = match l {
            Literal::String(s) => {
                let value = bytes(s.value.ok_or(UNSUPPORTED)?)?;
                let quote = if matches!(s.kind, LiteralStringKind::DoubleQuoted) {
                    '"'
                } else {
                    '\''
                };
                Value::new(string(value, quote), Ty::String).with_write_shape(WriteShape {
                    non_ascii: !value.is_ascii(),
                    ..WriteShape::default()
                })
            }
            Literal::Integer(n) => {
                let n = n
                    .value
                    .and_then(|v| i64::try_from(v).ok())
                    .ok_or(UNSUPPORTED)?;
                Value::new(n.to_string(), Ty::Int)
            }
            Literal::Float(n) if n.value.is_finite() => {
                Value::new(format!("{:?}", n.value.0), Ty::Float)
            }
            Literal::Float(_) => return Err(UNSUPPORTED),
            Literal::True(_) => Value::new("true", Ty::Bool),
            Literal::False(_) => Value::new("false", Ty::Bool).with_write_shape(WriteShape {
                array_or_empty: true,
                ..WriteShape::default()
            }),
            Literal::Null(_) => Value::new("None", Ty::None),
        };
        Ok(value.prove_plain())
    }

    fn interpolate(&mut self, composite: &CompositeString<'_>) -> Result<Value> {
        if matches!(composite, CompositeString::ShellExecute(_)) {
            return Err(IO);
        }
        if matches!(composite, CompositeString::Document(_)) {
            return Err(Issue(
                "php-raw",
                "convert the string with its original indentation or pass it in as a field. PHP strips indentation from these literals",
            ));
        }
        let mut pattern = String::new();
        let mut args = Vec::new();
        for part in composite.parts().iter() {
            let expression = match part {
                StringPart::Literal(l) => {
                    let literal = bytes(l.value.ok_or(UNSUPPORTED)?)?;
                    pattern.push_str(&escape_format(literal));
                    continue;
                }
                StringPart::Expression(e) => *e,
                StringPart::BracedExpression(e) => e.expression,
            };
            let value = self.expr(expression)?;
            if direct(expression).is_some() && value.ty == Ty::String {
                pattern.push('{');
                pattern.push_str(&value.code);
                pattern.push('}');
            } else {
                pattern.push_str("{}");
                args.push(if value.ty == Ty::Int {
                    value.code
                } else {
                    self.php_string(value)
                });
            }
        }
        Ok(format_value(&pattern, args))
    }

    pub(crate) fn isset(&mut self, expr: &Expression<'_>) -> Result<String> {
        if let Expression::ArrayAccess(a) = ungroup(expr) {
            return Ok(self.offset(a, "offset_isset")?.code);
        }
        Ok(format!("isset({})", self.optional_expr(expr)?.code))
    }

    pub(crate) fn offset(&mut self, a: &ArrayAccess<'_>, helper: &str) -> Result<Value> {
        let read = helper == "offset_get";
        let predicate = matches!(helper, "offset_isset" | "offset_empty");
        let receiver = if read {
            self.expr(a.array)?
        } else {
            self.optional_expr(a.array)?
        };
        if receiver.ty == Ty::UnprovenGroupedCollection {
            return Err(UNPROVEN_GROUP);
        }
        let index = self.expr(a.index)?;
        if !predicate
            && let Some(text) = literal_string(ungroup(a.array))
            && !text.is_ascii()
        {
            // Oxblade cannot store an isolated non-UTF-8 byte in a String.
            // A literal index that selects an ASCII byte is still safe.
            let position = index.code.parse::<i64>().ok().or_else(|| {
                literal_string(ungroup(a.index)).and_then(|key| key.trim_ascii().parse().ok())
            });
            if position.is_none_or(|position| {
                let index = if position < 0 {
                    text.len().checked_sub(position.unsigned_abs() as usize)
                } else {
                    usize::try_from(position).ok()
                };
                index
                    .and_then(|index| text.as_bytes().get(index))
                    .is_some_and(|byte| !byte.is_ascii())
            }) {
                return Err(Issue(
                    "string-offset",
                    "select or decode the PHP byte in the view model. Oxblade strings must be UTF-8",
                ));
            }
        }
        let receiver_code = if read || matches!(ungroup(a.array), Expression::ArrayAccess(_)) {
            receiver.code.clone()
        } else {
            format!("{} ?? None", receiver.wrap(21))
        };
        let code = if helper == "offset_empty" && receiver.ty.group_item().is_some() {
            format!("!php::offset_isset({receiver_code}, {})", index.code)
        } else {
            format!("php::{helper}({receiver_code}, {})", index.code)
        };
        if predicate {
            return Ok(Value::new(code, Ty::Bool));
        }
        // Keep declarations on the source indexing path even though the
        // dynamic lookup is emitted as a helper call.
        let path = format!("{}[{}]", receiver.collection_path(), index.code);
        let mut shape = receiver
            .write_shape
            .member(write_key(a.index, &index).as_deref());
        shape.from_offset = true;
        let ty = receiver
            .ty
            .group_item()
            .map(Ty::nullable)
            .or_else(|| self.variables.get(&path).copied())
            .unwrap_or(Ty::Unknown);
        if ty.is_php_collection() {
            shape.plain_value = false;
            shape.plain_children = false;
        }
        shape.non_ascii |= ty == Ty::String;
        Ok(Value::new(code, ty)
            .with_collection_path(&Value::new(path, Ty::Unknown))
            .with_write_shape(shape))
    }

    pub(crate) fn optional_expr(&mut self, expr: &Expression<'_>) -> Result<Value> {
        match ungroup(expr) {
            Expression::Variable(Variable::Direct(v)) => {
                self.local_value(name(bytes(v.name)?), true)
            }
            Expression::ArrayAccess(a) => self.offset(a, "offset_coalesce"),
            Expression::Access(Access::Property(p)) if has_offset_receiver(p.object) => {
                self.field_with_mode(p.object, &p.property, "?.", true)
            }
            Expression::Access(Access::NullSafeProperty(p)) if has_offset_receiver(p.object) => {
                self.field_with_mode(p.object, &p.property, "?.", true)
            }
            _ => self.expr(expr),
        }
    }

    fn field(
        &mut self,
        object: &Expression<'_>,
        selector: &ClassLikeMemberSelector<'_>,
        arrow: &str,
    ) -> Result<Value> {
        self.field_with_mode(object, selector, arrow, false)
    }

    fn field_with_mode(
        &mut self,
        object: &Expression<'_>,
        selector: &ClassLikeMemberSelector<'_>,
        arrow: &str,
        quiet: bool,
    ) -> Result<Value> {
        if let Some(value) = self.proxy_property(object, selector, arrow == "?.")? {
            return Ok(value);
        }
        let original = member_name(selector)?;
        let member = name(original);
        if matches!(member.as_str(), "name" | "value")
            && let Expression::Access(Access::ClassConstant(_)) = object
        {
            return if member == "value" {
                self.expr(object)
            } else {
                Err(UNSUPPORTED)
            };
        }
        let value = if quiet {
            self.optional_expr(object)?
        } else {
            self.expr(object)?
        };
        self.reject_bare_proxy(&value, original)?;
        let ty = if member == "attributes" {
            Ty::Attributes
        } else if value.code == "loop" || value.code.starts_with("loop.parent") {
            match member.as_str() {
                "first" | "last" | "even" | "odd" => Ty::Bool,
                "index" | "count" | "iteration" | "remaining" | "depth" => Ty::Int,
                _ => Ty::Unknown,
            }
        } else {
            Ty::Unknown
        };
        let shape = value.write_shape.member(Some(original));
        Ok(self
            .typed(format!("{}{arrow}{member}", value.wrap(90)), ty)
            .with_write_shape(shape))
    }

    fn widen_numeric_arm(value: &Value, joined: Ty) -> String {
        if joined == Ty::Number && matches!(value.ty, Ty::Int | Ty::Float) {
            format!("php::pos({})", value.code)
        } else {
            value.code.clone()
        }
    }

    fn ternary(&mut self, c: &Conditional<'_>) -> Result<Value> {
        let condition = self.expr(c.condition)?;
        let otherwise = self.expr(c.r#else)?;
        if let Some(e) = c.then {
            let then = self.expr(e)?;
            let truth = self.truth(condition);
            let echo = (then.echoes_collection() || otherwise.echoes_collection()).then(|| {
                format!(
                    "if {truth} {{ {} }} else {{ {} }}",
                    then.branch_echo(false),
                    otherwise.branch_echo(false)
                )
            });
            let ty = branch(then.ty, otherwise.ty);
            let then_code = Self::widen_numeric_arm(&then, ty);
            let code = if otherwise.ty == Ty::None {
                format!("if {truth} {{ {then_code} }}")
            } else {
                let otherwise_code = if otherwise.code.starts_with("if ") {
                    otherwise.code.clone()
                } else {
                    format!("{{ {} }}", Self::widen_numeric_arm(&otherwise, ty))
                };
                format!("if {truth} {{ {then_code} }} else {otherwise_code}")
            };
            let mut value = Value::new(code, ty).at(10);
            value.collection_echo = echo;
            value.write_shape = then.write_shape.join(&otherwise.write_shape);
            return Ok(value);
        }

        let ty = branch(condition.ty, otherwise.ty);
        let echoes_collection = condition.echoes_collection() || otherwise.echoes_collection();
        let shape = condition.write_shape.join(&otherwise.write_shape);
        let other_code = Self::widen_numeric_arm(&otherwise, ty);
        let value = if is_read(c.condition) {
            let then_code = Self::widen_numeric_arm(&condition, ty);
            let then_echo = echoes_collection.then(|| condition.branch_echo(false));
            let truth = self.truth(condition);
            let mut value = Value::new(
                format!("if {truth} {{ {then_code} }} else {{ {other_code} }}"),
                ty,
            )
            .at(10);
            value.collection_echo = then_echo.map(|then_echo| {
                format!(
                    "if {truth} {{ {then_echo} }} else {{ {} }}",
                    otherwise.branch_echo(false)
                )
            });
            value
        } else {
            let binding = "_oxblade_candidate";
            let truth = self.truth(Value::new(binding, condition.ty));
            let code = |then: &str, fallback: &str| {
                format!(
                    "(|{binding}| if {truth} {{ {then} }} else {{ {fallback} }})({})",
                    condition.code
                )
            };
            let then_code = Self::widen_numeric_arm(&Value::new(binding, condition.ty), ty);
            let mut value = Value::new(code(&then_code, &other_code), ty);
            if echoes_collection {
                value.collection_echo = Some(code(
                    &Value::new(binding, condition.ty).branch_echo(false),
                    &otherwise.branch_echo(false),
                ));
            }
            value
        };
        Ok(value.with_write_shape(shape))
    }

    fn unary(&mut self, u: &UnaryPrefix<'_>) -> Result<Value> {
        use UnaryPrefixOperator::*;
        let value = self.expr(u.operand)?;
        let result = match u.operator {
            Not(_) => {
                let condition = self.truth(value);
                if condition.starts_with("php::boolval(")
                    || condition.starts_with("filled(")
                    || condition
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    Value::new(format!("!{condition}"), Ty::Bool).at(80)
                } else {
                    Value::new(format!("!({condition})"), Ty::Bool).at(80)
                }
            }
            Plus(_) | Negation(_) if value.ty.needs_php_number() => {
                let helper = if matches!(u.operator, Plus(_)) {
                    "pos"
                } else {
                    "neg"
                };
                Value::new(format!("php::{helper}({})", value.code), Ty::Number)
            }
            Plus(_) | Negation(_) => {
                let value = if matches!(value.ty, Ty::Int | Ty::Float) {
                    value
                } else {
                    self.cast(value, Ty::Float)
                };
                if matches!(u.operator, Plus(_)) {
                    value
                } else {
                    Value::new(format!("-{}", value.wrap(81)), value.ty).at(80)
                }
            }
            IntCast(..) | IntegerCast(..) => self.cast(value, Ty::Int),
            FloatCast(..) | DoubleCast(..) | RealCast(..) => self.cast(value, Ty::Float),
            BoolCast(..) | BooleanCast(..) => Value::new(self.truth(value), Ty::Bool).at(30),
            StringCast(..) | BinaryCast(..) => Value::new(self.php_string(value), Ty::String),
            _ if u.operator.is_cast() => {
                return Err(Issue(
                    "cast",
                    "normalize the value in the view model. Oxblade cannot reproduce this PHP cast",
                ));
            }
            _ => return Err(UNSUPPORTED),
        };
        Ok(result.prove_plain())
    }

    fn cast(&mut self, value: Value, ty: Ty) -> Value {
        if value.ty == ty {
            return value;
        }
        if value.ty == Ty::Int && ty == Ty::Float {
            if let Ok(n) = value.code.parse::<i64>() {
                return Value::new(format!("{:?}", n as f64), ty);
            }
            return Value::new(format!("{} as f64", value.wrap(75)), ty).at(75);
        }
        if value.ty == Ty::Unknown {
            self.warn(format!(
                "Declare the type of {} in [types] if known. This expression uses PHP numeric conversion.",
                value.code
            ));
        }
        let function = if ty == Ty::Int { "intval" } else { "floatval" };
        Value::new(format!("php::{function}({})", value.code), ty)
    }

    pub(crate) fn php_string(&mut self, value: Value) -> String {
        match value.ty {
            Ty::String => value.code,
            Ty::Int => format!("{}.to_string()", value.wrap(90)),
            _ => {
                if value.ty == Ty::Unknown {
                    self.warn(format!(
                        "Declare the type of {} in [types] if known. This expression uses PHP string conversion.",
                        value.code
                    ));
                }
                format!("php::strval({})", value.code)
            }
        }
    }

    pub(crate) fn loop_condition(&mut self, expr: &Expression<'_>) -> Result<String> {
        let value = match ungroup(expr) {
            Expression::Binary(comparison) => self.binary(comparison, true)?,
            _ => self.expr(expr)?,
        };
        Ok(self.truth(value))
    }

    fn binary(&mut self, b: &Binary<'_>, loop_comparison: bool) -> Result<Value> {
        use BinaryOperator::*;
        if matches!(b.operator, StringConcat(_)) {
            return self.concat(b);
        }
        let mut left = if matches!(b.operator, NullCoalesce(_)) {
            self.optional_expr(b.lhs)?
        } else {
            self.expr(b.lhs)?
        };
        let mut right = self.expr(b.rhs)?;
        let (op, ty, precedence) = match b.operator {
            NullCoalesce(_) => {
                let ty = if left.ty == Ty::None {
                    right.ty
                } else {
                    branch(left.ty, right.ty)
                };
                let mut value =
                    Value::new(format!("{} ?? {}", left.wrap(21), right.wrap(20)), ty).at(20);
                if left.echoes_collection() || right.echoes_collection() {
                    value.collection_echo = Some(format!(
                        "{} ?? {}",
                        left.branch_echo(true),
                        right.branch_echo(false)
                    ));
                }
                value.write_shape = left.write_shape.join(&right.write_shape);
                return Ok(value);
            }

            Identical(_) | NotIdentical(_) => {
                if left.may_be_collection_object() || right.may_be_collection_object() {
                    return Err(COLLECTION_OBJECT);
                }
                let negate = matches!(b.operator, NotIdentical(_));
                if left.ty != right.ty
                    && matches!(ungroup(b.lhs), Expression::Literal(_))
                    && matches!(ungroup(b.rhs), Expression::Literal(_))
                {
                    return Ok(Value::new(negate.to_string(), Ty::Bool));
                }
                if left.ty == right.ty
                    && matches!(
                        left.ty,
                        Ty::Int | Ty::Float | Ty::Bool | Ty::String | Ty::None
                    )
                {
                    (if negate { "!=" } else { "==" }, Ty::Bool, 40)
                } else {
                    // Collection membership compares types before values, unlike the
                    // strict Rust operator, which errors on a mixed-type comparison.
                    return Ok(Value::new(
                        strict_comparison(&left.code, &right.code, negate),
                        Ty::Bool,
                    )
                    .at(if negate { 80 } else { 90 }));
                }
            }
            Spaceship(_) => {
                if !left.write_shape.proven_plain() || !right.write_shape.proven_plain() {
                    if left.ty == Ty::Unknown || right.ty == Ty::Unknown {
                        self.warn(format!(
                            "Declare operand types for {} in [types]. Rust ordering needs compatible types.",
                            self.raw(b)
                        ));
                    }
                    return Ok(Value::new(
                        format!("{}.cmp({}) as i8", left.wrap(90), right.code),
                        Ty::Int,
                    )
                    .at(75));
                }
                return Ok(Value::new(
                    format!("php::spaceship({}, {})", left.code, right.code),
                    Ty::Int,
                ));
            }
            LessThan(_) | LessThanOrEqual(_) | GreaterThan(_) | GreaterThanOrEqual(_) => {
                let dynamic = |ty| matches!(ty, Ty::Unknown | Ty::PhpValue | Ty::String);
                if loop_comparison
                    && ((left.ty.is_numeric() && dynamic(right.ty))
                        || (dynamic(left.ty) && right.ty.is_numeric()))
                {
                    return Ok(Value::new(
                        format!(
                            "php::numeric_cmp({}, {}) {} 0",
                            left.code,
                            right.code,
                            self.raw(&b.operator)
                        ),
                        Ty::Bool,
                    )
                    .at(40));
                }
                let op = self.raw(&b.operator);
                if (left.ty != right.ty || !matches!(left.ty, Ty::Int | Ty::Float))
                    && left.write_shape.proven_plain()
                    && right.write_shape.proven_plain()
                {
                    return Ok(Value::new(
                        format!("php::rel('{op}', {}, {})", left.code, right.code),
                        Ty::Bool,
                    ));
                }
                if (!left.write_shape.proven_plain() || !right.write_shape.proven_plain())
                    && (left.ty == Ty::Unknown || right.ty == Ty::Unknown)
                {
                    self.warn(format!(
                        "Declare operand types for {} in [types]. Rust ordering needs compatible types.",
                        self.raw(b)
                    ));
                }
                (op, Ty::Bool, 40)
            }
            Equal(_) | NotEqual(_) | AngledNotEqual(_) => {
                if left.may_be_collection_object() || right.may_be_collection_object() {
                    return Err(COLLECTION_OBJECT);
                }
                let negated = !matches!(b.operator, Equal(_));
                if left.ty.same_scalar_equality(right.ty) {
                    (if negated { "!=" } else { "==" }, Ty::Bool, 40)
                } else {
                    if left.ty == Ty::Unknown || right.ty == Ty::Unknown {
                        self.warn(format!(
                            "Declare operand types for {} in [types] if known. This comparison uses PHP loose equality.",
                            self.raw(b)
                        ));
                    }
                    return Ok(Value::new(
                        format!(
                            "{}php::loose_eq({}, {})",
                            if negated { "!" } else { "" },
                            left.code,
                            right.code
                        ),
                        Ty::Bool,
                    )
                    .at(80));
                }
            }
            And(_) | LowAnd(_) | Or(_) | LowOr(_) | LowXor(_) => {
                let (op, rank) = match b.operator {
                    And(_) | LowAnd(_) => ("&&", 35),
                    Or(_) | LowOr(_) => ("||", 30),
                    _ => ("^", 45),
                };
                if left.ty != Ty::Bool {
                    left = Value::new(self.truth(left), Ty::Bool).at(40);
                }
                if right.ty != Ty::Bool {
                    right = Value::new(self.truth(right), Ty::Bool).at(40);
                }
                (op, Ty::Bool, rank)
            }
            Addition(_) | Subtraction(_) | Multiplication(_) | Division(_) | Modulo(_)
            | Exponentiation(_) => {
                if left.ty.is_collection() || right.ty.is_collection() {
                    return Err(Issue(
                        "php-raw",
                        "compute the array operation in the view model. Rust numeric operators do not implement PHP array union",
                    ));
                }
                let op = self.raw(&b.operator);
                let helper = match b.operator {
                    Addition(_) => "add",
                    Subtraction(_) => "sub",
                    Multiplication(_) => "mul",
                    Division(_) => "div",
                    Modulo(_) => "rem",
                    Exponentiation(_) => {
                        let ty = if left.ty == Ty::Int && right.ty == Ty::Int {
                            Ty::Int
                        } else {
                            Ty::Float
                        };
                        if left.ty == Ty::Unknown || right.ty == Ty::Unknown {
                            self.warn(format!(
                                "Declare operand types for {} in [types]. Review how float coercion affects integer precision and numeric strings.",
                                self.raw(b)
                            ));
                        }
                        left = self.cast(left, ty);
                        right = self.cast(right, ty);
                        return Ok(Value::new(
                            format!("{}.pow({})", left.wrap(90), right.code),
                            ty,
                        ));
                    }
                    _ => return Err(UNSUPPORTED),
                };
                if left.ty.needs_php_number() || right.ty.needs_php_number() {
                    let ty = if matches!(b.operator, Modulo(_)) {
                        Ty::Int
                    } else {
                        Ty::Number
                    };
                    return Ok(Value::new(
                        format!("php::{helper}({}, {})", left.code, right.code),
                        ty,
                    ));
                }
                // Keep the 0.3.3 lowering and static types on the typed path.
                let ty = if matches!(b.operator, Modulo(_))
                    || (!matches!(b.operator, Division(_))
                        && left.ty == Ty::Int
                        && right.ty == Ty::Int)
                {
                    Ty::Int
                } else {
                    Ty::Float
                };
                left = self.cast(left, ty);
                right = self.cast(right, ty);
                (
                    op,
                    ty,
                    if matches!(b.operator, Addition(_) | Subtraction(_)) {
                        50
                    } else {
                        60
                    },
                )
            }
            _ => return Err(UNSUPPORTED),
        };
        let (lhs_min, rhs_min) = if precedence == 40 {
            (41, 41)
        } else {
            (precedence, precedence + 1)
        };
        Ok(Value::new(
            format!("{} {op} {}", left.wrap(lhs_min), right.wrap(rhs_min)),
            ty,
        )
        .at(precedence))
    }

    fn concat(&mut self, root: &Binary<'_>) -> Result<Value> {
        fn flatten<'a>(e: &'a Expression<'a>, terms: &mut Vec<&'a Expression<'a>>) {
            match e {
                Expression::Binary(b) if matches!(b.operator, BinaryOperator::StringConcat(_)) => {
                    flatten(b.lhs, terms);
                    flatten(b.rhs, terms);
                }
                _ => terms.push(e),
            }
        }
        let mut terms = Vec::new();
        flatten(root.lhs, &mut terms);
        flatten(root.rhs, &mut terms);
        let values = terms
            .iter()
            .map(|e| self.expr(e))
            .collect::<Result<Vec<_>>>()?;
        if values.iter().all(|v| v.ty == Ty::String) {
            return Ok(Value::new(
                values
                    .iter()
                    .map(|v| v.wrap(51))
                    .collect::<Vec<_>>()
                    .join(" + "),
                Ty::String,
            )
            .at(50)
            .prove_plain());
        }
        let mut pattern = String::new();
        let mut args = Vec::new();
        for (e, value) in terms.into_iter().zip(values) {
            if let Some(text) = literal_string(e) {
                pattern.push_str(&escape_format(text));
            } else {
                pattern.push_str("{}");
                let arg = if matches!(value.ty, Ty::Int | Ty::String) {
                    value.code
                } else {
                    self.php_string(value)
                };
                args.push(arg);
            }
        }
        Ok(format_value(&pattern, args))
    }

    pub(crate) fn array<'b>(
        &mut self,
        entries: impl Iterator<Item = &'b ArrayElement<'b>> + std::clone::Clone,
        conditions: bool,
    ) -> Result<Value> {
        self.lower_array(entries, conditions, false)
    }

    pub(crate) fn array_as_map(&mut self, expression: &Expression<'_>) -> Result<Value> {
        match ungroup(expression) {
            Expression::Array(array) => self.lower_array(array.elements.iter(), false, true),
            Expression::LegacyArray(array) => self.lower_array(array.elements.iter(), false, true),
            _ => self.expr(expression),
        }
    }

    /// Translate an `@include*` data argument, normalizing literal variable keys to `snake_case`.
    pub(crate) fn include_data(&mut self, expression: &Expression<'_>) -> Result<Value> {
        match ungroup(expression) {
            Expression::Array(array) => self.include_data_entries(array.elements.iter()),
            Expression::LegacyArray(array) => self.include_data_entries(array.elements.iter()),
            Expression::Call(Call::Function(call))
                if direct(call.function).is_none()
                    && self
                        .raw(call.function)
                        .trim_start_matches('\\')
                        .eq_ignore_ascii_case("compact")
                    && Self::mapped(&self.config.helpers, self.raw(call.function)).is_none() =>
            {
                self.include_compact_data(&call.argument_list)
            }
            _ => Err(INCLUDE_DATA_DYNAMIC),
        }
    }

    fn include_data_entries<'b>(
        &mut self,
        entries: impl Iterator<Item = &'b ArrayElement<'b>>,
    ) -> Result<Value> {
        let mut seen = BTreeSet::new();
        let mut lowered = Vec::new();
        let mut shape = WriteShape {
            array_or_empty: true,
            ..WriteShape::plain()
        };
        for entry in entries {
            match entry {
                ArrayElement::KeyValue(kv) => {
                    let source_key = ungroup(kv.key);
                    let raw_key = match literal_string(source_key) {
                        Some(raw) => raw,
                        None if matches!(source_key, Expression::Literal(_)) => {
                            return Err(INCLUDE_DATA_INVALID_KEY);
                        }
                        None => return Err(INCLUDE_DATA_DYNAMIC),
                    };
                    let label = include_data_key(raw_key)?;
                    if !seen.insert(label.clone()) {
                        return Err(INCLUDE_DATA_COLLISION);
                    }
                    let value = self.expr(kv.value)?;
                    shape.set_member(Some(label.clone()), value.write_shape.clone());
                    if label == value.code
                        && direct(ungroup(kv.value)).is_some()
                        && !matches!(label.as_str(), "true" | "false" | "None")
                    {
                        lowered.push(label);
                    } else {
                        lowered.push(format!("{label}: {}", value.code));
                    }
                }
                ArrayElement::Variadic(_) => return Err(INCLUDE_DATA_DYNAMIC),
                ArrayElement::Value(_) | ArrayElement::Missing(_) => {
                    return Err(INCLUDE_DATA_INVALID_KEY);
                }
            }
        }
        let code = if lowered.is_empty() {
            "{}".into()
        } else {
            format!("{{ {} }}", lowered.join(", "))
        };
        Ok(Value::new(code, Ty::Map).with_write_shape(shape))
    }

    fn include_compact_data(&mut self, list: &ArgumentList<'_>) -> Result<Value> {
        let mut seen = BTreeSet::new();
        let mut lowered = Vec::new();
        let mut shape = WriteShape {
            array_or_empty: true,
            ..WriteShape::plain()
        };
        for arg in list.arguments.iter() {
            let Argument::Positional(p) = arg else {
                return Err(INCLUDE_DATA_DYNAMIC);
            };
            if p.ellipsis.is_some() {
                return Err(INCLUDE_DATA_DYNAMIC);
            }
            let inner = ungroup(p.value);
            let raw_key = match literal_string(inner) {
                Some(raw) => raw,
                None if matches!(inner, Expression::Literal(_)) => {
                    return Err(INCLUDE_DATA_INVALID_KEY);
                }
                None => return Err(INCLUDE_DATA_DYNAMIC),
            };
            let label = include_data_key(raw_key)?;
            if !seen.insert(label.clone()) {
                return Err(INCLUDE_DATA_COLLISION);
            }
            let value = self.local_value(label.clone(), false)?;
            shape.set_member(Some(label.clone()), value.write_shape.clone());
            if label == value.code && !matches!(label.as_str(), "true" | "false" | "None") {
                lowered.push(label);
            } else {
                lowered.push(format!("{label}: {}", value.code));
            }
        }
        let code = if lowered.is_empty() {
            "{}".into()
        } else {
            format!("{{ {} }}", lowered.join(", "))
        };
        Ok(Value::new(code, Ty::Map).with_write_shape(shape))
    }

    /// Normalize a literal `@each` item variable name argument to `snake_case`.
    pub(crate) fn each_item_name(&mut self, expression: &Expression<'_>) -> Result<Value> {
        let inner = ungroup(expression);
        match inner {
            Expression::Literal(Literal::String(s)) => {
                let raw = bytes(s.value.ok_or(INCLUDE_DATA_INVALID_KEY)?)?;
                let normalized = include_data_key(raw)?;
                let quote = if matches!(s.kind, LiteralStringKind::DoubleQuoted) {
                    '"'
                } else {
                    '\''
                };
                Ok(Value::new(string(&normalized, quote), Ty::String).prove_plain())
            }
            Expression::Literal(_) => Err(INCLUDE_DATA_INVALID_KEY),
            _ => {
                if let Some(raw_var) = direct(inner) {
                    let var = name(raw_var);
                    if !self.unset.contains(&var)
                        && let Some(literal) = self.literal_strings.get(&var)
                    {
                        let normalized = include_data_key(literal)?;
                        if normalized == *literal {
                            return self.expr(expression);
                        }
                    }
                }
                Err(INCLUDE_DATA_DYNAMIC)
            }
        }
    }

    fn lower_array<'b>(
        &mut self,
        entries: impl Iterator<Item = &'b ArrayElement<'b>> + std::clone::Clone,
        conditions: bool,
        force_map: bool,
    ) -> Result<Value> {
        let keyed = force_map
            || entries.clone().any(|entry| match entry {
                ArrayElement::KeyValue(pair) => !conditions || css_positional_key(pair.key),
                _ => false,
            });
        let mut automatic_key = NextArrayIndex::First;
        let mut shape = WriteShape {
            array_or_empty: true,
            ..WriteShape::plain()
        };
        let entries = entries
            .enumerate()
            .map(|(index, e)| match e {
                ArrayElement::Value(v) => {
                    let value = self.expr(v.value)?;
                    let key = if keyed { automatic_key.append()? } else { index as i64 };
                    shape.set_member(Some(key.to_string()), value.write_shape);
                    if keyed {
                        Ok(format!("[{key}]: {}", value.code))
                    } else {
                        Ok(value.code)
                    }
                }
                ArrayElement::KeyValue(kv) => {
                    let source_key = ungroup(kv.key);
                    let key = self.expr(kv.key)?;
                    let shape_key = write_key(kv.key, &key);
                    let literal = literal_string(source_key);
                    let positional = conditions
                        && (css_positional_key(source_key) || (keyed && key.ty == Ty::Int));
                    if conditions && !positional && !known_named_css_key(source_key) {
                        return Err(Issue(
                            "php-raw",
                            "use a literal CSS key or prepare the CSS text in the view model. PHP treats numeric keys as positional values",
                        ));
                    }
                    if conditions && !keyed {
                        let value = self.expr(kv.value)?;
                        return Ok(format!("{} => {}", key.code, self.truth(value)));
                    }
                    let label = if let Some(literal) = literal {
                        if let Some(n) = canonical_integer_key(literal) {
                            automatic_key.observe(Some(n));
                            format!("[{n}]")
                        } else if identifier(literal) {
                            literal.to_owned()
                        } else {
                            key.code
                        }
                    } else {
                        if !conditions || positional {
                            automatic_key.observe(
                                (key.ty == Ty::Int).then(|| key.code.parse::<i64>().ok()).flatten(),
                            );
                        }
                        format!("[{}]", key.code)
                    };
                    let value = self.expr(kv.value)?;
                    shape.set_member(shape_key, value.write_shape.clone());
                    if label == value.code && identifier(&label) && !conditions {
                        Ok(label)
                    } else {
                        let value = if conditions && !positional {
                            self.truth(value)
                        } else {
                            value.code
                        };
                        Ok(format!("{label}: {value}"))
                    }
                }
                _ => Err(Issue(
                    "php-raw",
                    "expand the entries in the view model. PHP unpacking determines the keys and can overwrite an earlier entry",
                )),
            })
            .collect::<Result<Vec<_>>>()?;
        let body = entries.join(", ");
        Ok(if keyed {
            let code = if body.is_empty() {
                "{}".into()
            } else {
                format!("{{ {body} }}")
            };
            Value::new(code, Ty::Map).with_write_shape(shape)
        } else {
            Value::new(format!("[{body}]"), Ty::List).with_write_shape(shape)
        })
    }

    fn closure(
        &mut self,
        parameters: &FunctionLikeParameterList<'_>,
        e: &Expression<'_>,
    ) -> Result<Value> {
        let mut names = Vec::new();
        for p in parameters.parameters.iter() {
            if p.ampersand.is_some() || p.ellipsis.is_some() || p.default_value.is_some() {
                return Err(CLOSURE);
            }
            names.push(name(bytes(p.variable.name)?));
        }
        let saved = self.variables.clone();
        let saved_shapes = self.write_shapes.clone();
        let shadowed = self.shadowed.clone();
        for parameter in &names {
            self.variables.remove(parameter);
            self.write_shapes.remove(parameter);
            self.shadowed.insert(parameter.clone());
        }
        let body = self.expr(e);
        self.variables = saved;
        self.write_shapes = saved_shapes;
        self.shadowed = shadowed;
        let body = body?;
        let expression = if body.ty == Ty::Map && body.code.starts_with('{') {
            format!("({})", body.code)
        } else {
            body.code
        };
        Ok(Value::new(format!("|{}| {expression}", names.join(", ")), Ty::Callable).at(5))
    }

    fn match_expr(&mut self, m: &Match<'_>) -> Result<Value> {
        let subject = self.expr(m.expression)?;
        let guarded = subject.code == "true";
        let mut arms = Vec::new();
        let mut ty = None;
        for arm in m.arms.iter() {
            let v = self.expr(arm.expression())?;
            ty = Some(ty.map_or(v.ty, |prior| common(prior, v.ty)));
            let pattern = match arm {
                MatchArm::Default(_) => "_".into(),
                MatchArm::Expression(a) if guarded => {
                    let guards = a
                        .conditions
                        .iter()
                        .map(|condition| {
                            let value = self.expr(condition)?;
                            Ok(if value.ty == Ty::Bool {
                                value.wrap(31)
                            } else {
                                format!("{} == true", value.wrap(41))
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    format!("_ if {}", guards.join(" || "))
                }
                MatchArm::Expression(a) => a
                    .conditions
                    .iter()
                    .map(|condition| {
                        if !matches!(condition, Expression::Literal(_)) {
                            return Err(Issue(
                                "php-raw",
                                "rewrite dynamic match arms as ordered conditions. Oxblade patterns cannot evaluate those PHP expressions",
                            ));
                        }
                        Ok(self.expr(condition)?.code)
                    })
                    .collect::<Result<Vec<_>>>()?
                    .join(" | "),
            };
            arms.push((pattern, v));
        }
        let shape = arms
            .iter()
            .map(|(_, v)| v.write_shape.clone())
            .reduce(|a, b| a.join(&b))
            .unwrap_or_default();
        let ty = ty.unwrap_or(Ty::Unknown);
        let arms = arms
            .into_iter()
            .map(|(pattern, value)| {
                let value = Self::widen_numeric_arm(&value, ty);
                if value.starts_with('{') {
                    // In an arm, a leading brace starts a statement block, not a map.
                    format!("{pattern} => ({value})")
                } else {
                    format!("{pattern} => {value}")
                }
            })
            .collect::<Vec<_>>();
        Ok(Value::new(
            format!(
                "match {} {{ {} }}",
                if guarded { "()" } else { &subject.code },
                arms.join(", ")
            ),
            ty,
        )
        .at(10)
        .with_write_shape(shape))
    }
}

/// PHP 8.4 appends at zero only before the first integer key. Afterwards, even
/// a negative largest integer key determines the next index.
enum NextArrayIndex {
    First,
    After(i64),
    Unknown,
}

impl NextArrayIndex {
    fn append(&mut self) -> Result<i64> {
        let index = match *self {
            Self::First => 0,
            Self::After(key) => key.checked_add(1).ok_or(Issue(
                "php-raw",
                "remove the implicit entry or write out its key. PHP cannot append after the maximum integer key",
            ))?,
            Self::Unknown => return Err(Issue(
                "php-raw",
                "write out the array keys or construct it in the view model. The next implicit index depends on the computed key at runtime",
            )),
        };
        *self = Self::After(index);
        Ok(index)
    }

    fn observe(&mut self, key: Option<i64>) {
        *self = match (&*self, key) {
            (Self::First, Some(key)) => Self::After(key),
            (Self::After(previous), Some(key)) => Self::After((*previous).max(key)),
            (_, None) | (Self::Unknown, _) => Self::Unknown,
        };
    }
}

pub(crate) fn identifier(raw: &str) -> bool {
    !raw.is_empty()
        && raw
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i != 0 && b.is_ascii_digit()))
}

pub(crate) fn include_data_key(raw: &str) -> Result<String> {
    if !identifier(raw) {
        return Err(INCLUDE_DATA_INVALID_KEY);
    }
    let normalized = name(raw);
    if !identifier(&normalized) {
        return Err(INCLUDE_DATA_INVALID_KEY);
    }
    Ok(normalized)
}

pub(crate) fn member_name<'a>(member: &ClassLikeMemberSelector<'a>) -> Result<&'a str> {
    match member {
        ClassLikeMemberSelector::Identifier(id) => bytes(id.value),
        _ => Err(Issue(
            "php-raw",
            "choose a fixed Rust field or method or compute the lookup in the view model. PHP dynamic dispatch has no direct equivalent",
        )),
    }
}

fn strict_comparison(left: &str, right: &str, negate: bool) -> String {
    format!(
        "{}[{left}].contains_strict({right})",
        if negate { "!" } else { "" },
    )
}

fn common(a: Ty, b: Ty) -> Ty {
    if a == b {
        a
    } else if a.is_numeric() && b.is_numeric() {
        Ty::Number
    } else if matches!(
        (a, b),
        (Ty::Array, Ty::List | Ty::Map) | (Ty::List | Ty::Map, Ty::Array)
    ) {
        Ty::Array
    } else if a.group_depth() > 0
        || b.group_depth() > 0
        || matches!(a, Ty::UnprovenGroupedCollection)
        || matches!(b, Ty::UnprovenGroupedCollection)
    {
        Ty::UnprovenGroupedCollection
    } else {
        Ty::Unknown
    }
}

/// The shared type for two alternatives. A collection can retain its type across
/// a null branch; heterogeneous values can carry their own echo expression.
pub(crate) fn branch(a: Ty, b: Ty) -> Ty {
    let common = common(a, b);
    let php_echo = |ty: Ty| {
        matches!(
            ty,
            Ty::Bool | Ty::Float | Ty::OptionalBool | Ty::OptionalFloat | Ty::PhpValue | Ty::Number
        )
    };
    if common.is_numeric() || a == b {
        common
    } else if a.is_php_collection()
        && (b == Ty::None || a.required_collection() == b.required_collection())
    {
        a.nullable()
    } else if b.is_php_collection() && a == Ty::None {
        b.nullable()
    } else if common != Ty::UnprovenGroupedCollection && (php_echo(a) || php_echo(b)) {
        Ty::PhpValue
    } else {
        common
    }
}

pub(crate) fn has_offset_receiver(mut expr: &Expression<'_>) -> bool {
    loop {
        expr = match ungroup(expr) {
            Expression::ArrayAccess(_) => return true,
            Expression::Access(Access::Property(p)) => p.object,
            Expression::Access(Access::NullSafeProperty(p)) => p.object,
            _ => return false,
        };
    }
}

pub(crate) fn ungroup<'a, 'php>(mut expr: &'a Expression<'php>) -> &'a Expression<'php> {
    while let Expression::Parenthesized(group) = expr {
        expr = group.expression;
    }
    expr
}

fn canonical_integer_key(text: &str) -> Option<i64> {
    text.parse::<i64>().ok().filter(|n| n.to_string() == text)
}

fn css_positional_key(expr: &Expression<'_>) -> bool {
    match ungroup(expr) {
        Expression::Literal(Literal::Integer(_)) => true,
        Expression::UnaryPrefix(expr)
            if matches!(
                expr.operator,
                UnaryPrefixOperator::Negation(_) | UnaryPrefixOperator::Plus(_)
            ) =>
        {
            matches!(
                ungroup(expr.operand),
                Expression::Literal(Literal::Integer(_))
            )
        }
        expr => literal_string(expr).is_some_and(oxblade::attributes::is_numeric_css_key),
    }
}

fn known_named_css_key(expr: &Expression<'_>) -> bool {
    let expr = ungroup(expr);
    if literal_string(expr).is_some_and(|text| !oxblade::attributes::is_numeric_css_key(text)) {
        return true;
    }
    // A byte outside PHP's numeric syntax cannot be made numeric by a
    // concatenated operand or an interpolated value.
    fn nonnumeric(fragment: &[u8]) -> bool {
        fragment.iter().any(|&byte| {
            !matches!(byte, b'0'..=b'9' | b'.' | b'+' | b'-' | b'e' | b'E' | b' ' | b'\t'..=b'\r')
        })
    }

    fn has_nonnumeric_fragment(expr: &Expression<'_>) -> bool {
        let expr = ungroup(expr);
        match expr {
            Expression::Binary(binary) if matches!(binary.operator, BinaryOperator::StringConcat(_)) => {
                has_nonnumeric_fragment(binary.lhs) || has_nonnumeric_fragment(binary.rhs)
            }
            Expression::CompositeString(CompositeString::Interpolated(text)) => text.parts.iter().any(|part| {
                matches!(part, StringPart::Literal(literal) if literal.value.is_some_and(nonnumeric))
            }),
            _ => literal_string(expr).is_some_and(|text| nonnumeric(text.as_bytes())),
        }
    }

    has_nonnumeric_fragment(expr)
}

fn is_read(e: &Expression<'_>) -> bool {
    match e {
        Expression::Variable(Variable::Direct(_)) | Expression::Literal(_) => true,
        Expression::Parenthesized(p) => is_read(p.expression),
        Expression::ArrayAccess(a) => is_read(a.array) && is_read(a.index),
        Expression::Access(Access::Property(p)) => is_read(p.object),
        Expression::Access(Access::NullSafeProperty(p)) => is_read(p.object),
        _ => false,
    }
}

fn escape_format(raw: &str) -> String {
    raw.replace('{', "{{").replace('}', "}}")
}

fn format_value(pattern: &str, args: Vec<String>) -> Value {
    let pattern = string(pattern, '\'');
    let suffix = if args.is_empty() {
        String::new()
    } else {
        format!(", {}", args.join(", "))
    };
    Value::new(format!("format({pattern}{suffix})"), Ty::String).prove_plain()
}

fn is_builtin_class(raw: &str) -> bool {
    matches!(
        raw.trim_start_matches('\\'),
        "Str"
            | "Illuminate\\Support\\Str"
            | "Number"
            | "Illuminate\\Support\\Number"
            | "Arr"
            | "Illuminate\\Support\\Arr"
            | "Js"
            | "Illuminate\\Support\\Js"
            | "Carbon"
            | "CarbonImmutable"
            | "Illuminate\\Support\\Carbon"
            | "Carbon\\Carbon"
            | "Carbon\\CarbonImmutable"
    )
}
