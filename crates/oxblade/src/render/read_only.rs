use std::borrow::Cow;

use crate::{
    ast::{Expr, ExprKind, InlineKind},
    compile::read_only,
    eval::check_value,
};

use super::*;

impl<'a, L: Loader> Renderer<'_, 'a, L> {
    pub(super) fn render_read_only(
        mut self,
        source: Source,
        program: Arc<Program>,
        layers: impl IntoIterator<Item = ValueMap<'a>>,
    ) -> Result<String> {
        let mut layers = layers.into_iter();
        let first = layers.next();
        let rest: Vec<_> = layers.collect();
        let request = self.request;
        let errors = OnceCell::new();
        let mut out = Buffer::default();
        let result = (|| {
            // A parent layout can invoke callbacks that start a new renderer with this budget.
            let _depth = self.budget.enter_view(None)?;
            let budget = self.budget.clone();
            let lookup = |name: &str| -> Result<_> {
                let layered = rest
                    .iter()
                    .rev()
                    .chain(first.iter())
                    .find_map(|layer| lookup_layer(layer, name));
                Ok(match (layered, name) {
                    (Some(value), _) => Some(Cow::Borrowed(value)),
                    (None, "user") => request.user.as_ref().map(Cow::Borrowed),
                    (None, "errors") => {
                        if errors.get().is_none() {
                            for (key, value) in &request.errors {
                                budget.charge_work(key.len())?;
                                value.charge_copy(&budget)?;
                            }
                        }
                        let bags = errors.get_or_init(|| Rc::new(request.errors.clone()));
                        Some(Cow::Owned(errors::error_bag(Rc::clone(bags), "default")))
                    }
                    _ => None,
                })
            };
            self.read_nodes(&program.template.nodes, &lookup, &mut out, 0)?;
            if let Some(index) = program.read_only_layout {
                let node = &program.template.nodes[index];
                let NodeKind::Inline { args, .. } = &node.kind else {
                    return Err(at(fault("invalid read-only layout"), node.span));
                };
                if program.layout_separator {
                    self.write(&mut out, "\n")?;
                }
                let name = self.read_literal(args.first(), node.span)?;
                let layout_source = self
                    .env
                    .loader
                    .load(name)
                    .map_err(|error| at(error, node.span))?;
                self.plain_sources.push(source.clone());
                self.programs.insert(source.clone(), Arc::clone(&program));
                self.frames.push(Frame {
                    name: source.name.clone(),
                    span: None,
                });

                let parent = self.layout_program(&layout_source, node.span)?;
                let layout = if parent.read_only
                    && (self.marker_config.is_none() || parent.structural.is_empty())
                {
                    self.read_child(&layout_source, &parent.template.nodes, &lookup, node.span)
                } else {
                    let mut eval = self.env.evaluator(
                        first.into_iter().chain(rest),
                        request,
                        self.budget.clone(),
                    );
                    eval.with_view(ValueMap::new(), false, |eval| {
                        self.named_view(name, &layout_source, eval, Some(node.span), None)
                    })
                }
                .map_err(|error| at(error, node.span))?;
                self.append(&mut out, layout)?;
            }
            Ok(())
        })();
        if let Err(mut error) = result {
            if error.chain.is_empty() {
                error.chain.push(Frame {
                    name: source.name.clone(),
                    span: None,
                });
            }
            if self.plain_sources.is_empty() {
                self.plain_sources.push(source);
            }
            return Err(self.diagnostic(error));
        }
        out.trim_view();
        Ok(out.text)
    }

    fn layout_program(&mut self, source: &Source, span: Span) -> Result<Arc<Program>> {
        let result = if self.frames.len() >= self.env.options.limits.depth.min(128) {
            Err(Error::new(
                ErrorKind::Limit,
                "view render depth limit exceeded",
                span,
            ))
        } else {
            self.program(source)
        };
        result.map_err(|mut error| {
            if error.chain.is_empty() {
                error.chain.clone_from(&self.frames);
                error.chain.push(Frame {
                    name: source.name.clone(),
                    span: Some(span),
                });
            }
            at(error, span)
        })
    }

    pub(super) fn read_included_view(
        &mut self,
        source: &Source,
        eval: &Evaluator<'a>,
        span: Span,
    ) -> Option<Result<Buffer>> {
        if !self.implicit_budget
            || self.frames.len() >= self.env.options.limits.depth.min(128)
            || !self.env.extensions.creators.is_empty()
            || !self.env.extensions.composers.is_empty()
        {
            return None;
        }
        let program = self
            .programs
            .get(source)
            .filter(|program| {
                program.read_only && (self.marker_config.is_none() || program.structural.is_empty())
            })?
            .clone();
        Some(self.read_child(
            source,
            &program.template.nodes,
            &|name| Ok(eval.lookup_ref(name)),
            span,
        ))
    }

    fn read_child<'l>(
        &mut self,
        source: &Source,
        nodes: &[Node],
        lookup: &impl Fn(&str) -> Result<Option<Cow<'l, Value<'a>>>>,
        span: Span,
    ) -> Result<Buffer>
    where
        'a: 'l,
    {
        let mut out = self.buffers.pop().unwrap_or_default();
        self.read_nodes(nodes, lookup, &mut out, self.nesting)
            .map_err(|mut error| {
                if error.chain.is_empty() {
                    error.chain.clone_from(&self.frames);
                    error.chain.push(Frame {
                        name: source.name.clone(),
                        span: Some(span),
                    });
                }
                error
            })?;
        out.trim_view();
        Ok(out)
    }

    pub(super) fn read_nodes<'l>(
        &mut self,
        nodes: &[Node],
        lookup: &impl Fn(&str) -> Result<Option<Cow<'l, Value<'a>>>>,
        out: &mut Buffer,
        depth: usize,
    ) -> Result<()>
    where
        'a: 'l,
    {
        if depth >= 128 {
            return Err(Error::new(
                ErrorKind::Limit,
                "render block nesting limit exceeded",
                nodes.first().map(|node| node.span),
            ));
        }
        for node in nodes {
            if !matches!(node.kind, NodeKind::Text(_) | NodeKind::Comment) {
                self.budget
                    .charge_work(1)
                    .map_err(|error| at(error, node.span))?;
            }
            let result = match &node.kind {
                NodeKind::Text(text) => self.write(out, text),
                NodeKind::Comment => Ok(()),
                NodeKind::Echo(kind, expr) => self
                    .read_expr(expr, lookup)
                    .and_then(|value| self.echo(out, *kind, &value)),
                NodeKind::Conditional(branches) => {
                    let mut result = Ok(());
                    for branch in branches {
                        let matched = if let Some(test) = &branch.test {
                            let Some((expr, expected)) = read_only::test_operand(test) else {
                                return Err(at(fault("invalid read-only condition"), branch.span));
                            };
                            self.read_expr(expr, lookup)
                                .and_then(|value| match &*value {
                                    Value::Bool(value)
                                    | Value::Json(serde_json::Value::Bool(value)) => Ok(*value),
                                    _ => boolean(&value),
                                })
                                .map_err(|error| at(error, branch.span))
                                .map(|actual| actual == expected)
                        } else {
                            Ok(true)
                        };
                        match matched {
                            Ok(false) => {}
                            Ok(true) => {
                                result = self.read_nodes(&branch.body, lookup, out, depth + 1);
                                break;
                            }
                            Err(error) => {
                                result = Err(error);
                                break;
                            }
                        }
                    }
                    result
                }
                _ => self.read_layout_instruction(node, lookup, out, depth),
            };
            result.map_err(|error| at(error, node.span))?;
        }
        Ok(())
    }

    #[inline(never)]
    fn read_layout_instruction<'l>(
        &mut self,
        node: &Node,
        lookup: &impl Fn(&str) -> Result<Option<Cow<'l, Value<'a>>>>,
        out: &mut Buffer,
        depth: usize,
    ) -> Result<()>
    where
        'a: 'l,
    {
        match &node.kind {
            NodeKind::Section {
                name, body, end, ..
            } => {
                let name = self.read_literal(Some(name), node.span)?;
                let mut capture = Buffer::default();
                self.read_nodes(body, lookup, &mut capture, depth + 1)?;
                self.section(name, capture, end)?;
                if *end == SectionEnd::Show {
                    self.write_section(out, name)?;
                }
                Ok(())
            }
            NodeKind::Inline {
                kind: InlineKind::Yield,
                args,
                ..
            } => {
                let name = self.read_literal(args.first(), node.span)?;
                self.write_section(out, name).map(|_| ())
            }
            NodeKind::Inline {
                kind: InlineKind::Extends,
                ..
            } => Ok(()),
            _ => Err(fault("invalid read-only instruction")),
        }
    }

    fn read_expr<'l>(
        &self,
        expr: &Expr,
        lookup: &impl Fn(&str) -> Result<Option<Cow<'l, Value<'a>>>>,
    ) -> Result<Cow<'l, Value<'a>>>
    where
        'a: 'l,
    {
        let read_name = |expr: &Expr| {
            self.budget.charge_work(1)?;
            let name =
                read_only::name(expr).ok_or_else(|| fault("invalid read-only expression"))?;
            let value = lookup(name)?
                .ok_or_else(|| fault(format!("undefined variable or constant `{name}`")))?;
            self.check_read_value(&value)?;
            Ok(value)
        };
        if let ExprKind::Field { receiver, name, .. } = &expr.kind {
            let value = read_name(receiver).map_err(|error| at(error, receiver.span))?;
            return Evaluator::read_field(&value, name, false, &self.budget)
                .and_then(|value| {
                    self.check_read_value(&value)?;
                    Ok(Cow::Owned(value))
                })
                .map_err(|error| at(error, expr.span));
        }
        read_name(expr).map_err(|error| at(error, expr.span))
    }

    fn read_literal<'p>(&self, expr: Option<&'p Expr>, span: Span) -> Result<&'p str> {
        let expr = expr.ok_or_else(|| at(fault("missing read-only name"), span))?;
        let name = read_only::literal_string(expr)
            .ok_or_else(|| at(fault("invalid read-only name"), span))?;
        if name.len() > self.env.options.limits.output {
            return Err(Error::new(
                ErrorKind::Limit,
                "render output limit exceeded while evaluating text",
                expr.span,
            ));
        }
        Ok(name)
    }

    fn check_read_value(&self, value: &Value<'a>) -> Result<()> {
        let limits = self.env.options.limits;
        check_value(value, limits.expansion, limits.output)
    }
}

fn lookup_layer<'l, 'a>(layer: &'l ValueMap<'a>, name: &str) -> Option<&'l Value<'a>> {
    // At most a few string comparisons, with no hash setup for the common
    // case of a small page context.
    if layer.len() <= 4 {
        layer
            .iter()
            .find_map(|(key, value)| (key == name).then_some(value))
    } else {
        layer.get(name)
    }
}
