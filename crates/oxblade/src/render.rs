//! Executes view programs with per-render layout, stack and component state.

pub mod components;
mod directives;
pub(crate) mod errors;
mod extension_views;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use indexmap::IndexMap;

use crate::{
    ast::{BlockKind, EchoKind, LoopKind, Node, NodeKind, SectionEnd},
    compile::Program,
    engine::{Environment, RequestContext},
    error::{Error, ErrorKind, Frame, Result},
    eval::{Evaluator, at, equal},
    library::{boolean, fault, php_space},
    loader::{Loader, Source},
    span::{SourceMap, Span},
    value::{Value, ValueMap},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Normal,
    Break(usize),
    Continue(usize),
}

impl Flow {
    fn leave_loop(self) -> Option<Self> {
        match self {
            Self::Normal | Self::Continue(1) => None,
            Self::Break(1) => Some(Self::Normal),
            Self::Break(depth) => Some(Self::Break(depth.saturating_sub(1))),
            Self::Continue(depth) => Some(Self::Continue(depth.saturating_sub(1))),
        }
    }
}

#[derive(Default, Clone)]
struct Buffer {
    text: String,
    parents: Vec<usize>,
}

impl Buffer {
    fn trim_view(&mut self) {
        let start = self.text.len() - self.text.trim_start_matches(php_space).len();
        self.text.drain(..start);
        for position in &mut self.parents {
            *position = position.saturating_sub(start);
        }
    }

    fn append(&mut self, other: Self) {
        let offset = self.text.len();
        self.text.push_str(&other.text);
        self.parents
            .extend(other.parents.into_iter().map(|pos| pos + offset));
    }
}

#[derive(Default)]
struct Stack {
    push: IndexMap<usize, Vec<Buffer>>,
    prepend: IndexMap<usize, Vec<Buffer>>,
}

impl Stack {
    fn buffers(&self) -> impl Iterator<Item = &Buffer> {
        self.prepend
            .values()
            .rev()
            .flat_map(|group| group.iter().rev())
            .chain(self.push.values().flatten())
    }
}

#[derive(Default)]
struct ViewState<'a> {
    layouts: Vec<Layout>,
    props: Option<components::Markup<'a>>,
}

struct Layout {
    name: crate::ast::Expr,
    data: Option<crate::ast::Expr>,
    first: bool,
    span: Span,
}

#[derive(PartialEq, Eq, Hash)]
enum OnceKey {
    Explicit(String),
    Source(Span),
}

pub(crate) struct Renderer<'e, 'a, L> {
    env: &'e Environment<L>,
    request: &'e RequestContext<'a>,
    sources: SourceMap,
    programs: HashMap<String, Arc<Program>>,
    frames: Vec<Frame>,
    sections: IndexMap<String, Buffer>,
    stacks: HashMap<String, Stack>,
    fragments: HashMap<String, String>,
    once: HashSet<OnceKey>,
    slots: Vec<ValueMap<'a>>,
    component_data: Vec<components::Incoming<'a>>,
    remaining: usize,
    nesting: usize,
}

impl<'e, 'a, L: Loader> Renderer<'e, 'a, L> {
    pub(crate) fn new(env: &'e Environment<L>, request: &'e RequestContext<'a>) -> Self {
        Self {
            env,
            request,
            sources: SourceMap::new(),
            programs: HashMap::new(),
            frames: Vec::new(),
            sections: IndexMap::new(),
            stacks: HashMap::new(),
            fragments: HashMap::new(),
            once: HashSet::new(),
            slots: Vec::new(),
            component_data: Vec::new(),
            remaining: env.options.limits.output,
            nesting: 0,
        }
    }

    pub(crate) fn render(
        self,
        name: &str,
        eval: Evaluator<'a>,
        fragment: Option<&str>,
    ) -> Result<String> {
        let source = self.env.loader.load(name)?;
        self.render_source(name, source, eval, fragment)
    }

    fn view(
        &mut self,
        source: Source,
        eval: Evaluator<'a>,
        call: Option<Span>,
        props: Option<components::Markup<'a>>,
    ) -> Result<Buffer> {
        let name = source.name.clone();
        self.named_view(&name, source, eval, call, props)
    }

    fn named_view(
        &mut self,
        name: &str,
        source: Source,
        mut eval: Evaluator<'a>,
        call: Option<Span>,
        props: Option<components::Markup<'a>>,
    ) -> Result<Buffer> {
        self.frames.push(Frame {
            name: source.name.clone(),
            span: call,
        });
        let result = if self.frames.len() > self.env.options.limits.depth.min(128) {
            Err(Error::new(
                ErrorKind::Limit,
                "view render depth limit exceeded",
                call,
            ))
        } else {
            self.apply_view_events(name, &mut eval)
                .and_then(|()| self.run_view(source, &mut eval, props))
        };
        let result = result.map_err(|mut error| {
            if error.chain.is_empty() {
                error.chain.clone_from(&self.frames);
            }
            error
        });
        self.frames.pop();
        result
    }

    fn run_view(
        &mut self,
        source: Source,
        eval: &mut Evaluator<'a>,
        props: Option<components::Markup<'a>>,
    ) -> Result<Buffer> {
        let program = if let Some(program) = self.programs.get(&source.name) {
            program.clone()
        } else {
            let program = self.env.compile_source(&source, &mut self.sources)?;
            self.programs.insert(source.name, program.clone());
            program
        };
        let mut output = Buffer::default();
        let mut state = ViewState {
            layouts: Vec::new(),
            props,
        };
        if self.nodes(&program.template.nodes, eval, &mut state, &mut output)? != Flow::Normal {
            return Err(at(
                fault("break or continue exceeds enclosing loop depth"),
                program.template.span,
            ));
        }
        if program.layout_separator && !state.layouts.is_empty() {
            self.write(&mut output, "\n")?;
        }
        for layout in state.layouts.into_iter().rev() {
            let rendered = self.layout(layout, eval)?;
            self.append(&mut output, rendered)?;
        }
        output.trim_view();
        Ok(output)
    }

    fn nodes(
        &mut self,
        nodes: &[Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        if self.nesting >= 128 {
            return Err(Error::new(
                ErrorKind::Limit,
                "render block nesting limit exceeded",
                nodes.first().map(|node| node.span),
            ));
        }
        self.nesting += 1;
        let result = self.run_nodes(nodes, eval, state, out);
        self.nesting -= 1;
        result
    }

    fn run_nodes(
        &mut self,
        nodes: &[Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        for node in nodes {
            let flow = self
                .node(node, eval, state, out)
                .map_err(|error| at(error, node.span))?;
            if flow != Flow::Normal {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn scoped_nodes(
        &mut self,
        nodes: &[Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        eval.scoped(|eval| self.nodes(nodes, eval, state, out))
    }

    fn node(
        &mut self,
        node: &Node,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        match &node.kind {
            NodeKind::Inline { kind, args, .. } => {
                self.inline(kind, args, eval, state, out, node.span)
            }
            NodeKind::Conditional(branches) => self.branches(branches, eval, state, out),
            NodeKind::Component(component) => {
                self.component(component, eval, state, out, node.span)
            }
            NodeKind::Slot(slot) => self.slot(slot, eval, state, out),
            NodeKind::While { .. } | NodeKind::Loop { .. } | NodeKind::Switch { .. } => {
                self.iteration_node(&node.kind, eval, state, out)
            }
            NodeKind::Section { .. } | NodeKind::Block { .. } | NodeKind::PushIf(_) => {
                self.capture_node(node, eval, state, out)
            }
            _ => self.leaf(&node.kind, eval, state, out),
        }
    }

    fn branches(
        &mut self,
        branches: &[crate::ast::Branch],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        for branch in branches {
            let result = eval.scoped(|eval| {
                if let Some(test) = &branch.test
                    && !self
                        .condition(test, eval)
                        .map_err(|err| at(err, branch.span))?
                {
                    return Ok(None);
                }
                self.nodes(&branch.body, eval, state, out).map(Some)
            })?;
            if let Some(flow) = result {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn leaf(
        &mut self,
        kind: &NodeKind,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        match kind {
            NodeKind::Text(text) => self.write(out, text)?,
            NodeKind::Comment => {}
            NodeKind::Use(tree) => eval.import(tree),
            NodeKind::Echo(kind, expr) => {
                let value = eval.eval(expr)?;
                self.write(out, &self.echo(*kind, &value)?)?;
            }
            NodeKind::Code(statements) => eval.execute(statements)?,
            NodeKind::Props(props) => self.component_props(props, eval, state)?,
            NodeKind::Inject(field) => {
                let ty = field.ty.as_deref().unwrap_or(&field.name);
                let service = self
                    .env
                    .injections
                    .get(ty)
                    .ok_or_else(|| fault(format!("no service registered for `{ty}`")))?;
                eval.bind(field.name.clone(), service(&[])?, false);
            }
            NodeKind::Aware(fields) => self.component_aware(fields, eval)?,
            _ => return Err(fault("invalid leaf instruction")),
        }
        Ok(Flow::Normal)
    }

    fn iteration_node(
        &mut self,
        kind: &NodeKind,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        match kind {
            NodeKind::Loop {
                kind,
                pattern,
                iterable,
                body,
                empty,
            } => {
                let value = eval.eval(iterable)?;
                let entries = eval.entries(&value)?;
                let count = entries.len();
                if count == 0
                    && let Some(empty) = empty
                {
                    return self.scoped_nodes(empty, eval, state, out);
                }
                let parent = eval.lookup("loop").unwrap_or(Value::Null);
                let depth = match parent.field("depth") {
                    Some(Value::Int(depth)) => depth.saturating_add(1),
                    _ => 1,
                };
                for (index, (key, value)) in entries.into_iter().enumerate() {
                    eval.charge_iteration()?;
                    let flow = eval.scoped(|eval| {
                        if *kind != LoopKind::For {
                            eval.bind(
                                "loop".into(),
                                loop_value(index, count, depth, parent.clone()),
                                false,
                            );
                        }
                        eval.loop_binding(pattern, key, value, *kind != LoopKind::For)?;
                        self.nodes(body, eval, state, out)
                    })?;
                    if let Some(flow) = flow.leave_loop() {
                        return Ok(flow);
                    }
                }
            }
            NodeKind::While { test, body } => {
                while boolean(&eval.eval(test)?)? {
                    eval.charge_iteration()?;
                    if let Some(flow) = self.scoped_nodes(body, eval, state, out)?.leave_loop() {
                        return Ok(flow);
                    }
                }
            }
            NodeKind::Switch { value, arms } => {
                let value = eval.eval(value)?;
                let mut selected = None;
                let mut default = None;
                for (index, arm) in arms.iter().enumerate() {
                    if let Some(test) = &arm.test {
                        if equal(&value, &eval.eval(test)?).map_err(|error| at(error, arm.span))? {
                            selected = Some(index);
                            break;
                        }
                    } else {
                        default = Some(index);
                    }
                }
                if let Some(first) = selected.or(default) {
                    for arm in &arms[first..] {
                        match self.scoped_nodes(&arm.body, eval, state, out)? {
                            Flow::Normal => {}
                            Flow::Break(1) | Flow::Continue(1) => break,
                            Flow::Break(depth) => return Ok(Flow::Break(depth - 1)),
                            Flow::Continue(depth) => return Ok(Flow::Continue(depth - 1)),
                        }
                    }
                }
            }
            _ => return Err(fault("invalid iteration instruction")),
        }
        Ok(Flow::Normal)
    }

    fn capture_node(
        &mut self,
        node: &Node,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        match &node.kind {
            NodeKind::Section {
                name,
                content,
                body,
                end,
            } => {
                let name = self.name_arg(Some(name), eval)?;
                let (captured, flow) = if let Some(content) = content {
                    let text = self.echo(EchoKind::Escaped, &eval.eval(content)?)?;
                    let mut capture = Buffer::default();
                    self.write(&mut capture, &text)?;
                    (capture, Flow::Normal)
                } else {
                    self.capture(body, eval, state)?
                };
                self.section(&name, captured, end)?;
                if *end == SectionEnd::Show
                    && let Some(section) = self.sections.get(&name)
                {
                    self.write(out, &section.text.clone())?;
                }
                return Ok(flow);
            }
            NodeKind::Block { kind, args, body } => match kind {
                BlockKind::Once => {
                    if self.once_key(args.first(), node.span, eval)? {
                        return self.scoped_nodes(body, eval, state, out);
                    }
                }
                BlockKind::Fragment => {
                    let name = self.name_arg(args.first(), eval)?;
                    let (captured, flow) = self.capture(body, eval, state)?;
                    self.fragments.insert(name, captured.text.clone());
                    self.append(out, captured)?;
                    return Ok(flow);
                }
                BlockKind::Push
                | BlockKind::PushOnce
                | BlockKind::Prepend
                | BlockKind::PrependOnce => {
                    let once = matches!(kind, BlockKind::PushOnce | BlockKind::PrependOnce);
                    if !once || self.once_key(args.get(1), node.span, eval)? {
                        let name = self.name_arg(args.first(), eval)?;
                        let (captured, flow) = self.capture(body, eval, state)?;
                        self.push(
                            name,
                            captured,
                            matches!(kind, BlockKind::Prepend | BlockKind::PrependOnce),
                        );
                        return Ok(flow);
                    }
                }
                BlockKind::Component | BlockKind::ComponentFirst => {
                    let (buffer, flow) =
                        self.legacy_component(kind, args, body, eval, state, node.span)?;
                    self.append(out, buffer)?;
                    return Ok(flow);
                }
                BlockKind::Slot => return self.legacy_slot(args, body, eval, state),
                BlockKind::Lang => {
                    let (captured, flow) = self.capture(body, eval, state)?;
                    if let Some(helper) = self.env.helpers.get("__") {
                        let mut values = vec![Value::string(
                            captured.text.trim_matches(php_space).to_owned(),
                        )];
                        values.extend(eval.arguments(args)?);
                        self.write(out, &helper(&values)?.display()?)?;
                    } else {
                        self.append(out, captured)?;
                    }
                    return Ok(flow);
                }
            },
            NodeKind::PushIf(branches) => {
                for branch in branches {
                    if let Some(test) = &branch.condition
                        && !boolean(&eval.eval(test)?)?
                    {
                        continue;
                    }
                    let name = self.name_arg(Some(&branch.stack), eval)?;
                    let (captured, flow) = self.capture(&branch.body, eval, state)?;
                    self.push(name, captured, false);
                    return Ok(flow);
                }
            }
            _ => return Err(fault("invalid capture instruction")),
        }
        Ok(Flow::Normal)
    }

    fn capture(
        &mut self,
        nodes: &[Node],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
    ) -> Result<(Buffer, Flow)> {
        let mut captured = Buffer::default();
        let flow = self.scoped_nodes(nodes, eval, state, &mut captured)?;
        Ok((captured, flow))
    }

    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or_else(|| Error::new(ErrorKind::Limit, "render output limit exceeded", None))?;
        Ok(())
    }

    fn write(&mut self, out: &mut Buffer, text: &str) -> Result<()> {
        self.charge(text.len())?;
        out.text.push_str(text);
        Ok(())
    }

    fn append(&mut self, out: &mut Buffer, buffer: Buffer) -> Result<()> {
        self.charge(buffer.text.len())?;
        out.append(buffer);
        Ok(())
    }

    fn echo(&self, kind: EchoKind, value: &Value<'a>) -> Result<String> {
        if value.is_trusted_html() || value.is_null() {
            return value.display();
        }
        if kind == EchoKind::Raw {
            return Err(fault("raw echo requires trusted HTML"));
        }
        let text = value.display()?;
        if self.env.plain_text {
            return Ok(text);
        }
        Ok(crate::encode::e_with_double_encode(
            &text,
            self.env.options.double_encode,
        ))
    }

    fn push(&mut self, name: String, buffer: Buffer, prepend: bool) {
        let stack = self.stacks.entry(name).or_default();
        let groups = if prepend {
            &mut stack.prepend
        } else {
            &mut stack.push
        };
        groups.entry(self.frames.len()).or_default().push(buffer);
    }

    fn once_key(
        &mut self,
        expr: Option<&crate::ast::Expr>,
        span: Span,
        eval: &mut Evaluator<'a>,
    ) -> Result<bool> {
        let key = if let Some(expr) = expr {
            OnceKey::Explicit(eval.eval(expr)?.display()?)
        } else {
            OnceKey::Source(span)
        };
        Ok(self.once.insert(key))
    }

    fn section(&mut self, name: &str, capture: Buffer, end: &SectionEnd) -> Result<()> {
        let position = self
            .sections
            .get_index_of(name)
            .unwrap_or(self.sections.len());
        let existing = self.sections.shift_remove(name);
        let capture = match (end, existing) {
            (SectionEnd::Append, Some(mut existing)) => {
                self.append(&mut existing, capture)?;
                existing
            }
            (SectionEnd::Overwrite, _) | (_, None) => capture,
            (_, Some(existing)) if existing.parents.is_empty() => existing,
            (_, Some(existing)) => {
                let mut out = Buffer::default();
                let mut start = 0;
                for position in existing.parents {
                    self.write(&mut out, &existing.text[start..position])?;
                    self.append(&mut out, capture.clone())?;
                    start = position;
                }
                self.write(&mut out, &existing.text[start..])?;
                out
            }
        };
        self.sections
            .shift_insert(position, name.to_owned(), capture);
        Ok(())
    }
}

fn loop_value<'a>(index: usize, count: usize, depth: i64, parent: Value<'a>) -> Value<'a> {
    Value::Map(
        [
            ("index", Value::Int(index as i64)),
            ("iteration", Value::Int(index as i64 + 1)),
            ("remaining", Value::Int((count - index - 1) as i64)),
            ("count", Value::Int(count as i64)),
            ("first", Value::Bool(index == 0)),
            ("last", Value::Bool(index + 1 == count)),
            ("even", Value::Bool(!index.is_multiple_of(2))),
            ("odd", Value::Bool(index.is_multiple_of(2))),
            ("depth", Value::Int(depth)),
            ("parent", parent),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect(),
    )
}
