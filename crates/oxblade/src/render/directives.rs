use crate::error::LimitDiagnostic;
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    sync::Arc,
};

use crate::{
    ast::{Condition, ConditionKind, EchoKind, Expr, ExprKind, InlineKind, Literal},
    error::Result,
    eval::Eval,
    extend::{
        BlockCallback, Body, BodyCapture, BodyCaptureHtml, DirectiveContext, DirectiveOutput,
        DirectiveSource,
    },
    library::{self, boolean, fault, integer, key, string},
    value::{Value, ValueMap},
};

use super::{Buffer, Flow, Layout, Loader, Renderer, Source, Span, ViewState};

enum CapturedText<'a> {
    Eager(&'a str),
    Lazy(Arc<String>),
}

struct CaptureCredit<'a> {
    text: CapturedText<'a>,
    parents: Vec<usize>,
    markers: Option<Box<super::MarkerLedger>>,
    forwarded: bool,
}

// Only the first write of the entire original body can reuse its capture charge.
struct CapturedBodyBudget<'a> {
    budget: &'a crate::engine::RenderBudget,
    credit: Cell<Option<CaptureCredit<'a>>>,
}

impl crate::extend::DirectiveBudget for CapturedBodyBudget<'_> {
    fn response_budget(&self) -> &crate::engine::RenderBudget {
        self.budget
    }

    fn charge_write(
        &self,
        html: &str,
        parents: &mut Vec<usize>,
        markers: Option<&mut Option<Box<super::MarkerLedger>>>,
        offset: usize,
    ) -> Result<()> {
        let Some(mut credit) = self.credit.take() else {
            return crate::extend::charge_literal_write(self.budget, html, markers, offset);
        };
        let marked = markers.is_some();
        let original = match &credit.text {
            CapturedText::Eager(body) => body,
            CapturedText::Lazy(body) => body.as_str(),
        };
        let result = if std::ptr::eq(html, original) {
            (|| -> Result<()> {
                if let Some(target) = markers {
                    if let Some(ledger) = credit.markers.as_deref() {
                        ledger.charge_copy_work(self.budget)?;
                        let backfill = if target.is_none() { parents.len() } else { 0 };
                        if backfill != 0 {
                            self.budget.charge_work(backfill)?;
                        }
                        if credit.forwarded {
                            let bytes = html.len().max(ledger.output_len(html.len()));
                            self.budget.charge_output(bytes.saturating_add(
                                std::mem::size_of_val(credit.parents.as_slice()),
                            ))?;
                        }
                        if target.is_none() && !parents.is_empty() {
                            let dest = target.get_or_insert_default();
                            for &pos in parents.iter() {
                                dest.parent_placeholder(pos);
                            }
                        }
                        super::MarkerLedger::append_clone(target, ledger, offset);
                    } else {
                        if credit.forwarded {
                            self.budget.charge_buffer_copy(html, &credit.parents)?;
                        }
                        super::MarkerLedger::push_parents(
                            target,
                            &credit.parents,
                            offset,
                            self.budget,
                        )?;
                    }
                } else if credit.forwarded {
                    self.budget.charge_buffer_copy(html, &credit.parents)?;
                }
                parents.extend(credit.parents.iter().map(|pos| pos + offset));
                credit.forwarded = true;
                Ok(())
            })()
        } else {
            crate::extend::charge_literal_write(self.budget, html, markers, offset)
        };
        if result.is_err()
            || !credit.forwarded
            || !credit.parents.is_empty()
            || credit.markers.is_some()
            || marked
        {
            self.credit.set(Some(credit));
        }
        result
    }
}

fn distinct_capture(mut captured: Buffer) -> Buffer {
    // An empty string with a marker must not match an unrelated empty write.
    if captured.text.is_empty() && (!captured.parents.is_empty() || captured.markers.is_some()) {
        captured.text.reserve_exact(1);
    }
    captured
}

impl<'a, L: Loader> Renderer<'_, 'a, L> {
    pub(super) fn condition(&self, condition: &Condition, eval: &mut Eval<'a, '_>) -> Result<bool> {
        use ConditionKind::*;
        self.budget.charge_work(1)?;
        let first = condition.args.first();
        Ok(match &condition.kind {
            If | Unless => boolean(&eval.eval(required(first)?)?)? == (condition.kind == If),
            Isset => {
                for arg in &condition.args {
                    if eval.optional(arg)?.is_null() {
                        return Ok(false);
                    }
                }
                true
            }
            Empty => blade_empty(&eval.optional(required(first)?)?),
            Auth | Guest => {
                let authenticated = if let Some(resolve) = self.env.helpers.get("@auth") {
                    boolean(&resolve(&eval.arguments(&condition.args)?)?)?
                } else {
                    self.request.user.is_some()
                };
                if authenticated && let Some(user) = &self.request.user {
                    eval.bind(crate::implicit::AUTH_USER.into(), user.clone(), false);
                }
                authenticated == (condition.kind == Auth)
            }
            Can | Cannot => {
                let args = eval.arguments(&condition.args)?;
                self.allows(&args)? == (condition.kind == Can)
            }
            CanAny => {
                let mut args = eval.arguments(&condition.args)?;
                let choices = eval.entries(required(args.first())?)?;
                let mut found = false;
                for (_, choice) in choices {
                    args[0] = choice;
                    found |= self.allows(&args)?;
                }
                found
            }
            Env => {
                let expected = eval.eval(required(first)?)?;
                if let Some(expected) = expected.as_str() {
                    self.request.environment == expected
                } else {
                    eval.entries(&expected)?
                        .iter()
                        .any(|(_, expected)| expected.as_str() == Some(&self.request.environment))
                }
            }
            Production => self.request.environment == "production",
            Session | Context => {
                let key = self.name_arg(first, eval)?;
                let value = if condition.kind == Session {
                    self.request.session.get(&key)
                } else {
                    self.request.context.get(&key)
                };
                if let Some(value) = value.filter(|value| !value.is_null()) {
                    eval.bind(crate::implicit::CONTEXT_VALUE.into(), value.clone(), false);
                    true
                } else {
                    false
                }
            }
            HasSection | SectionMissing => {
                let name = self.name_arg(first, eval)?;
                let exists = self
                    .sections
                    .read(|sections| sections.has_content(&name, &self.budget))?;
                exists == (condition.kind == HasSection)
            }
            HasStack => {
                let name = self.name_arg(first, eval)?;
                self.stacks.read(|state| state.contains(&name))
            }
            Error => {
                let field = self.name_arg(first, eval)?;
                let bag = if let Some(expr) = condition.args.get(1) {
                    self.name_arg(Some(expr), eval)?
                } else {
                    "default".to_owned()
                };
                if let Some(message) = super::errors::first_message(
                    &self.request.errors,
                    &bag,
                    &field,
                    eval.call_limits(),
                )? {
                    eval.bind(crate::implicit::ERROR_MESSAGE.into(), message, false);
                    true
                } else {
                    false
                }
            }
            Custom { name, negated } => {
                self.env
                    .check_condition(name, &eval.arguments(&condition.args)?)?
                    != *negated
            }
        })
    }

    fn allows(&self, args: &[Value<'a>]) -> Result<bool> {
        if let Some(resolve) = self.env.helpers.get("@can") {
            return boolean(&resolve(args)?);
        }
        let name = string(required(args.first())?)?;
        Ok(self.request.abilities.get(name).copied().unwrap_or(false))
    }

    pub(super) fn inline<'p>(
        &mut self,
        kind: &InlineKind,
        args: &'p [Expr],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<Flow> {
        use InlineKind::*;
        match kind {
            Include | IncludeIf | IncludeWhen | IncludeUnless | IncludeFirst | IncludeIsolated
            | Extends | ExtendsFirst => self.include(kind, args, eval, state, out, span)?,
            Each => self.each(args, eval, out, span)?,
            Custom(name) if self.env.extensions.function_directives.contains_key(name) => {
                self.inline_callback(name, args, eval, state, out, span)?;
            }
            Custom(name) if self.env.aliases.contains_key(name) => {
                self.include_alias(name, args, eval, out, span)?;
            }
            _ => return self.emit_inline(kind, args, eval, out),
        }
        Ok(Flow::Normal)
    }

    // Keep callback state out of the inline dispatch frame, which stays
    // live across recursive includes.
    fn inline_callback<'p>(
        &mut self,
        name: &str,
        args: &'p [Expr],
        eval: &mut Eval<'a, '_>,
        state: &ViewState<'a, 'p>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<()> {
        let args = eval.directive_arguments(args)?;
        let structural = self.structural_snapshot()?;
        let directive = &self.env.extensions.function_directives[name];
        let mut output = crate::extend::DirectiveOutput {
            text: &mut out.text,
            parents: &mut out.parents,
            markers: self.marker_config.is_some().then_some(&mut out.markers),
            budget: &self.budget,
            double_encode: self.env.options.double_encode,
        };
        let context = DirectiveContext {
            opener: directive_opener(state, span)?,
            request: self.callback_request(self.region_state.is_some())?,
            region_state: self.region_state.as_ref(),
            region_completion: self.region_completion.as_deref(),
            completion_rejection: self.completion_rejection.as_deref(),
            region_output: out.region_output,
            span,
            helper_call: &|name, values| eval.function(name, values),
            stacks: self.stack_context(0),
            plain_text: self.env.plain_text,
            body_has_deferred_parent: false,
            mount: state.mount_site(self.mount_ordinal(state, span)),
            structural: structural.as_deref(),
        };
        directive(args.as_args(), &mut output, &context)
    }

    pub(super) fn block_directive<'p>(
        &mut self,
        (name, span): (&str, Span),
        args: &'p [Expr],
        nodes: &'p [crate::ast::Node],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        let args = eval.directive_arguments(args)?;
        let callback = self
            .env
            .extensions
            .block_directives
            .get(name)
            .ok_or_else(|| fault(format!("missing block directive `{name}`")))?;
        let opener = directive_opener(state, span)?;
        match callback {
            BlockCallback::Eager(callback) => {
                if self.env.plain_text {
                    return Err(fault(
                        "a block directive cannot capture HTML in a plain-text render",
                    ));
                }
                let (captured, flow) = self.capture_marked(nodes, eval, state)?;
                if flow == Flow::CompleteRegion {
                    return Ok(flow);
                }
                let captured = distinct_capture(captured);
                let body = crate::Html::new(captured.text);
                let body_has_deferred_parent = !captured.parents.is_empty();
                let budget = CapturedBodyBudget {
                    budget: &self.budget,
                    credit: Cell::new(Some(CaptureCredit {
                        text: CapturedText::Eager(body.as_str()),
                        parents: captured.parents,
                        markers: captured.markers,
                        forwarded: false,
                    })),
                };
                let mut output = DirectiveOutput {
                    text: &mut out.text,
                    parents: &mut out.parents,
                    markers: self.marker_config.is_some().then_some(&mut out.markers),
                    budget: &budget,
                    double_encode: self.env.options.double_encode,
                };
                let structural = self.structural_snapshot()?;
                let context = DirectiveContext {
                    opener,
                    request: self.callback_request(self.region_state.is_some())?,
                    region_state: self.region_state.as_ref(),
                    region_completion: self.region_completion.as_deref(),
                    completion_rejection: self.completion_rejection.as_deref(),
                    region_output: out.region_output,
                    span,
                    helper_call: &|name, values| eval.function(name, values),
                    stacks: self.stack_context(0),
                    plain_text: self.env.plain_text,
                    body_has_deferred_parent,
                    mount: None,
                    structural: structural.as_deref(),
                };
                callback(args.as_args(), &body, &mut output, &context)?;
                Ok(flow)
            }
            BlockCallback::Lazy(callback) => {
                // Share the active context without borrowing through the renderer while
                // the deferred body has mutable access to it.
                let effective_request = self.callback_request_owner(true)?.cloned();
                let region_state = self.region_state.clone();
                let completion = self.region_completion.clone();
                let rejection = self.completion_rejection.clone();
                let stacks = self.stacks.clone();
                let shared_budget = self.budget.clone();
                let double_encode = self.env.options.double_encode;
                let budget = CapturedBodyBudget {
                    budget: &shared_budget,
                    credit: Cell::new(None),
                };
                let mut output = DirectiveOutput {
                    text: &mut out.text,
                    parents: &mut out.parents,
                    markers: self.marker_config.is_some().then_some(&mut out.markers),
                    budget: &budget,
                    double_encode,
                };
                let eval = RefCell::new(eval);
                let structural = self.structural_snapshot()?;
                let context = DirectiveContext {
                    opener,
                    request: effective_request.as_deref().unwrap_or(self.request),
                    region_state: region_state.as_ref(),
                    region_completion: completion.as_deref(),
                    completion_rejection: rejection.as_deref(),
                    region_output: out.region_output,
                    span,
                    helper_call: &|name, values| {
                        eval.try_borrow()
                            .map_err(|_| {
                                fault("cannot call a directive helper while rendering its body")
                            })?
                            .function(name, values)
                    },
                    stacks: super::StackContext::new(
                        &stacks,
                        &shared_budget,
                        self.stack_depth(0),
                        double_encode,
                        self.marker_config.is_some(),
                    ),
                    plain_text: self.env.plain_text,
                    body_has_deferred_parent: false,
                    mount: None,
                    structural: structural.as_deref(),
                };
                let mut flow = Flow::Normal;
                let mut render = |marked: bool| {
                    if self.region_completed() {
                        return Err(crate::eval::at(
                            fault("cannot render a block body after requesting region completion"),
                            span,
                        ));
                    }
                    if self.env.plain_text {
                        return Err(fault(
                            "a block directive cannot capture HTML in a plain-text render",
                        ));
                    }
                    let mut eval = eval.try_borrow_mut().map_err(|_| {
                        fault("cannot render a directive body during a directive helper call")
                    })?;
                    let (mut captured, body_flow) =
                        self.recoverable_capture_marked(nodes, &mut eval, state)?;
                    flow = body_flow;
                    let interrupted = matches!(body_flow, Flow::Break(_) | Flow::Continue(_));
                    let has_deferred_parent = !captured.parents.is_empty();
                    let html = if marked {
                        let parents = std::mem::take(&mut captured.parents);
                        BodyCaptureHtml::Marked(
                            captured
                                .prepare(self.request)
                                .into_marked_with_parents(parents),
                        )
                    } else {
                        let captured = distinct_capture(captured);
                        let text = Arc::new(captured.text);
                        budget.credit.set(Some(CaptureCredit {
                            text: CapturedText::Lazy(Arc::clone(&text)),
                            parents: captured.parents,
                            markers: captured.markers,
                            forwarded: false,
                        }));
                        BodyCaptureHtml::Clean(crate::Html::captured(text))
                    };
                    Ok(BodyCapture {
                        html,
                        interrupted,
                        has_deferred_parent,
                    })
                };
                callback(
                    args.as_args(),
                    Body::new(&mut render),
                    &mut output,
                    &context,
                )?;
                Ok(flow)
            }
        }
    }

    fn include_alias(
        &mut self,
        name: &str,
        args: &[Expr],
        eval: &mut Eval<'a, '_>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<()> {
        let view = self
            .env
            .aliases
            .get(name)
            .ok_or_else(|| fault("missing include alias"))?;
        let source = self.include_source(view)?;
        let data = self.data_arg(args.first(), eval)?;
        let rendered = eval.with_view(data, false, |eval| {
            self.named_view(view, &source, eval, Some(span), None)
        })?;
        self.append(out, rendered)
    }

    fn emit_inline(
        &mut self,
        kind: &InlineKind,
        args: &[Expr],
        eval: &mut Eval<'a, '_>,
        out: &mut Buffer,
    ) -> Result<Flow> {
        use InlineKind::*;
        match kind {
            Yield => {
                let name = self.borrowed_name_arg(args.first(), eval)?;
                if !self.write_section(out, &name)?
                    && let Some(default) = args.get(1)
                {
                    self.write_section_default(out, &eval.eval(default)?)?;
                }
            }
            Parent => {
                self.charge(1)?;
                let at = out.text.len();
                if self.marker_config.is_some() {
                    out.marker_ledger(&self.budget)?.parent_placeholder(at);
                }
                out.parents.push(at);
            }
            Stack => {
                let name = self.name_arg(args.first(), eval)?;
                let marked = self.marker_config.is_some();
                let found = self
                    .stacks
                    .read(|state| state.write(&name, out, &self.budget, marked))?;
                if !found && let Some(default) = args.get(1) {
                    self.echo(out, EchoKind::Escaped, &eval.eval(default)?)?;
                }
            }
            Class | Style => self.write(
                out,
                &css_attribute(eval, required(args.first())?, *kind == Class, true)?,
            )?,
            Checked | Selected | Disabled | Readonly | Required => {
                if boolean(&eval.eval(required(args.first())?)?)? {
                    self.write(
                        out,
                        match kind {
                            Checked => "checked",
                            Selected => "selected",
                            Disabled => "disabled",
                            Readonly => "readonly",
                            _ => "required",
                        },
                    )?;
                }
            }
            Bool => self.write(
                out,
                if boolean(&eval.eval(required(args.first())?)?)? {
                    "true"
                } else {
                    "false"
                },
            )?,
            Json | Js => {
                let values = eval.encoding_arguments(args)?;
                let (encoded, entries) = library::encode(
                    if *kind == Js { "js" } else { "json" },
                    &values,
                    eval.call_limits(),
                )?;
                eval.charge_expansion(entries)?;
                self.write(out, &encoded)?;
            }
            Csrf => {
                let token = self
                    .request
                    .session
                    .get("_token")
                    .filter(|value| !value.is_null())
                    .ok_or_else(|| fault("CSRF requires a session token"))?;
                crate::eval::write_csrf_field(string(token)?, |part| self.write(out, part))?;
            }
            Method => {
                let method = eval.eval(required(args.first())?)?;
                self.write(out, "<input type=\"hidden\" name=\"_method\" value=\"")?;
                crate::encode::escape_parts(string(&method)?, true, |part| self.write(out, part))?;
                self.write(out, "\">")?;
            }
            Unset => {
                for arg in args {
                    let ExprKind::Path(path) = &arg.kind else {
                        return Err(fault("@unset requires binding names"));
                    };
                    if let [name] = path.as_slice() {
                        eval.unset(name);
                    } else {
                        return Err(fault("@unset requires a local name"));
                    }
                }
            }
            Break | Continue => {
                let depth = if let Some(expr) = args.first() {
                    let value = eval.eval(expr)?;
                    match value.scalar() {
                        Value::Bool(false) => return Ok(Flow::Normal),
                        Value::Bool(true) => 1,
                        _ => usize::try_from(integer(&value)?)
                            .ok()
                            .filter(|depth| *depth > 0)
                            .ok_or_else(|| fault("break or continue depth must be positive"))?,
                    }
                } else {
                    1
                };
                return Ok(if *kind == Break {
                    Flow::Break(depth)
                } else {
                    Flow::Continue(depth)
                });
            }
            Dump | Dd => {
                if self.env.debug_directives {
                    self.debug_directive(*kind == Dd, args, eval, out)?;
                }
            }
            Lang | Choice => {
                let name = if matches!(kind, Lang) {
                    "__"
                } else {
                    "trans_choice"
                };
                let values = eval.arguments(args)?;
                self.write(out, &eval.function(name, values)?.display()?)?;
            }
            Vite | ViteReactRefresh | Fonts | Custom(_) => {
                let name = match kind {
                    Vite if self.env.helpers.contains_key("@vite") => "@vite",
                    Vite => "vite",
                    ViteReactRefresh => "vite_react_refresh",
                    Fonts => "fonts",
                    Custom(name) => name,
                    _ => return Err(fault("invalid directive")),
                };
                let values = eval.arguments(args)?;
                let helper = self
                    .env
                    .helpers
                    .get(name)
                    .ok_or_else(|| fault(format!("directive requires helper `{name}`")))?;
                let value = helper(&values)?;
                self.write(out, &value.display()?)?;
            }
            _ => return Err(fault(format!("unsupported directive {kind:?}"))),
        }
        Ok(Flow::Normal)
    }

    fn include<'p>(
        &mut self,
        kind: &InlineKind,
        args: &'p [Expr],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<()> {
        use InlineKind::*;
        let args = if matches!(kind, IncludeWhen | IncludeUnless) {
            let [test, rest @ ..] = args else {
                return Err(fault("missing include condition"));
            };
            if boolean(&eval.eval(test)?)? != (*kind == IncludeWhen) {
                return Ok(());
            }
            rest
        } else {
            args
        };
        let name = required(args.first())?;
        if matches!(kind, Extends | ExtendsFirst) {
            state.layouts.push(Layout {
                name,
                data: args.get(1),
                first: *kind == ExtendsFirst,
                span,
            });
            return Ok(());
        }
        let evaluated;
        let name = if *kind != IncludeFirst
            && let ExprKind::Literal(Literal::String(text)) = &name.kind
        {
            eval.check_value_bytes(Some(text.len()))
                .map_err(|error| crate::eval::at(error, name.span))?;
            text.as_str()
        } else {
            evaluated = eval.eval(name)?;
            if *kind == IncludeFirst {
                let (name, source) = self.required_first_view(&evaluated, eval)?;
                let data = self.data_arg(args.get(1), eval)?;
                let rendered = eval.with_view(data, false, |eval| {
                    self.named_view(&name, &source, eval, Some(span), None)
                })?;
                return self.append(out, rendered);
            }
            let name = string(&evaluated)?;
            eval.check_value_bytes(Some(name.len()))?;
            name
        };
        let source = if *kind == IncludeIf {
            let Some(source) = self.env.loader.find(name)? else {
                return Ok(());
            };
            std::rc::Rc::new(source)
        } else {
            self.include_source(name)?
        };
        let data = self.data_arg(args.get(1), eval)?;
        if *kind != IncludeIsolated
            && data.is_empty()
            && let Some(result) = self.read_included_view(&source, eval, span)
        {
            return self.append(out, result?);
        }
        let rendered = eval.with_view(data, *kind == IncludeIsolated, |eval| {
            self.named_view(name, &source, eval, Some(span), None)
        })?;
        self.append(out, rendered)
    }

    fn include_source(&mut self, name: &str) -> Result<std::rc::Rc<Source>> {
        if let Some(source) = self.included.get(name) {
            return Ok(source.clone());
        }
        let source = std::rc::Rc::new(self.env.loader.load(name)?);
        self.included.insert(name.to_owned(), source.clone());
        Ok(source)
    }

    pub(super) fn layout(&mut self, layout: Layout<'_>, eval: &mut Eval<'a, '_>) -> Result<Buffer> {
        let span = layout.span;
        (|| {
            let (name, source) = if layout.first {
                let name = eval.eval(layout.name)?;
                let (name, source) = self.required_first_view(&name, eval)?;
                (Cow::Owned(name), source)
            } else {
                let name = self.borrowed_name_arg(Some(layout.name), eval)?;
                let source = self.env.loader.load(&name)?;
                (name, source)
            };
            let data = self.data_arg(layout.data, eval)?;
            eval.with_view(data, false, |eval| {
                self.named_view(&name, &source, eval, Some(span), None)
            })
        })()
        .map_err(|error| crate::eval::at(error, span))
    }

    fn required_first_view(
        &self,
        value: &Value<'a>,
        eval: &Eval<'a, '_>,
    ) -> Result<(String, Source)> {
        let entries = eval.entries(value)?;
        let mut bytes = 0usize;
        for (_, value) in &entries {
            let name = string(value)?;
            bytes = bytes.saturating_add(name.len());
            eval.check_value_bytes(Some(bytes))?;
        }
        for (_, value) in &entries {
            let name = string(value)?;
            if let Some(source) = self.env.loader.find(name)? {
                return Ok((name.to_owned(), source));
            }
        }
        Err(fault("none of the candidate views were found"))
    }

    fn each(
        &mut self,
        args: &[Expr],
        eval: &mut Eval<'a, '_>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<()> {
        let [view, items, item, rest @ ..] = args else {
            return Err(fault("@each requires a view, items and a binding name"));
        };
        let view = self.name_arg(Some(view), eval)?;
        let item = self.name_arg(Some(item), eval)?;
        let items = eval.eval(items)?;
        let entries = eval.entries(&items)?;
        let fallback = if entries.is_empty() {
            if let Some(fallback) = rest.first() {
                let name = self.name_arg(Some(fallback), eval)?;
                if name.starts_with("raw|")
                    && !matches!(fallback.kind, ExprKind::Literal(Literal::String(_)))
                {
                    return Err(fault("raw @each fallback must be a template literal"));
                }
                Some(name)
            } else {
                None
            }
        } else {
            None
        };
        self.each_values(
            (&view, &item),
            entries,
            fallback.as_deref(),
            eval,
            out,
            Some(span),
        )
    }

    pub(super) fn each_values(
        &mut self,
        (view, item): (&str, &str),
        entries: Vec<(Value<'a>, Value<'a>)>,
        fallback: Option<&str>,
        eval: &mut Eval<'a, '_>,
        out: &mut Buffer,
        span: Option<Span>,
    ) -> Result<()> {
        if entries.is_empty() {
            if let Some(name) = fallback {
                if let Some(raw) = name.strip_prefix("raw|") {
                    self.write(out, raw)?;
                } else {
                    let source = self.env.loader.load(name)?;
                    let rendered = eval.with_view(ValueMap::new(), true, |eval| {
                        self.named_view(name, &source, eval, span, None)
                    })?;
                    self.append(out, rendered)?;
                }
            }
        } else {
            let source = if span.is_none() {
                self.env.loader.load_entry(view)?
            } else {
                self.env.loader.load(view)?
            };
            for (key, value) in entries {
                if span.is_none() {
                    self.sections.clear_local();
                    if self.request.render_state().is_none() {
                        self.stacks.clear();
                    } else {
                        self.stacks.clear_local();
                    }
                    self.fragments.clear();
                }
                eval.charge_iteration()?;
                let data = [
                    (crate::implicit::EACH_KEY.to_owned(), key),
                    (item.to_owned(), value),
                ]
                .into_iter()
                .collect();
                let rendered = eval.with_view(data, true, |eval| {
                    self.named_view(view, &source, eval, span, None)
                })?;
                self.append(out, rendered)?;
                if self.region_completed() {
                    break;
                }
            }
        }
        Ok(())
    }

    pub(super) fn borrowed_name_arg<'p>(
        &self,
        expr: Option<&'p Expr>,
        eval: &mut Eval<'a, '_>,
    ) -> Result<Cow<'p, str>> {
        let expr = required(expr)?;
        if let ExprKind::Literal(Literal::String(text)) = &expr.kind {
            eval.check_value_bytes(Some(text.len()))
                .map_err(|error| crate::eval::at(error, expr.span))?;
            return Ok(Cow::Borrowed(text));
        }
        self.name_arg(Some(expr), eval).map(Cow::Owned)
    }

    pub(super) fn name_arg(&self, expr: Option<&Expr>, eval: &mut Eval<'a, '_>) -> Result<String> {
        let value = eval.eval(required(expr)?)?;
        match value {
            Value::Str(text) => Ok(text.into_owned()),
            _ => Ok(string(&value)?.to_owned()),
        }
    }

    fn data_arg(&self, expr: Option<&Expr>, eval: &mut Eval<'a, '_>) -> Result<ValueMap<'a>> {
        let Some(expr) = expr else {
            return Ok(ValueMap::new());
        };
        let value = eval.eval(expr)?;
        let is_map = value.type_name() == "map"
            || matches!(&value, Value::Object(object) if object.native_map_len().is_some());
        if !is_map {
            return Err(fault("view data must be a map"));
        }
        eval.entries(&value)?
            .into_iter()
            .map(|(field, value)| Ok((key(&field)?, value)))
            .collect()
    }
}

fn directive_opener<'p>(
    state: &ViewState<'_, 'p>,
    span: Span,
) -> Result<(&'p DirectiveSource<'p>, u32)> {
    let source = state
        .directive_source
        .ok_or_else(|| fault("missing directive source"))?;
    Ok((source, span.start))
}

fn blade_empty(value: &Value<'_>) -> bool {
    match value {
        Value::List(items) => items.is_empty(),
        Value::Map(items) => items.is_empty(),
        Value::Json(serde_json::Value::Array(items)) => items.is_empty(),
        Value::Json(serde_json::Value::Object(items)) => items.is_empty(),
        Value::Object(object)
            if let Some(len) = object.native_seq_len().or_else(|| object.native_map_len()) =>
        {
            len == 0
        }
        value => match value.scalar() {
            Value::Null | Value::Bool(false) | Value::Int(0) => true,
            Value::Float(number) => number == 0.0,
            Value::Str(text) => matches!(text.as_ref(), "" | "0"),
            _ => false,
        },
    }
}

fn required<T>(expr: Option<&T>) -> Result<&T> {
    expr.ok_or_else(|| fault("missing directive argument"))
}

pub(super) fn css_attribute(
    eval: &mut Eval<'_, '_>,
    expr: &Expr,
    class: bool,
    wrapper: bool,
) -> Result<String> {
    let value = eval.eval(expr)?;
    let entries = if value.is_null()
        || value.as_str().is_some()
        || value.html_str().is_some()
        || matches!(
            value,
            Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::Json(serde_json::Value::Bool(_) | serde_json::Value::Number(_))
        ) {
        None
    } else {
        Some(eval.entries(&value)?)
    };
    let pieces = css_value(&value, class, eval.call_limits(), |_| {
        Ok(entries.unwrap_or_default())
    })?;
    if wrapper {
        Ok(format!(
            "{}=\"{}\"",
            if class { "class" } else { "style" },
            crate::encode::e(&pieces)
        ))
    } else {
        Ok(pieces)
    }
}

pub(super) fn css_value<'a>(
    value: &Value<'a>,
    class: bool,
    limits: crate::library::CallLimits<'_>,
    entries: impl FnOnce(&Value<'a>) -> Result<Vec<(Value<'a>, Value<'a>)>>,
) -> Result<String> {
    use serde_json::Value as Json;

    let max_bytes = limits.output;
    if value.is_null() {
        return Ok(String::new());
    }
    let entries = if value.as_str().is_some()
        || value.html_str().is_some()
        || matches!(
            value,
            Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::Json(Json::Bool(_) | Json::Number(_))
        ) {
        vec![(Value::Int(0), value.clone())]
    } else {
        entries(value)?
    };
    let mut css = String::new();
    let mut first = true;
    for (field, value) in &entries {
        let text = if let Some(field) = field.as_str()
            && !crate::attributes::is_numeric_css_key(field)
        {
            if !boolean(value)? {
                continue;
            }
            Cow::Borrowed(field)
        } else if value.is_null() {
            continue;
        } else {
            positional_css_text(value, class, limits)?
        };
        let text = if class {
            text.as_ref()
        } else {
            text.trim_end_matches(';')
        };
        if css
            .len()
            .saturating_add(text.len())
            .saturating_add(usize::from(!first) + usize::from(!class))
            > max_bytes
        {
            return Err(LimitDiagnostic::CssOutput.error(None));
        }
        if !first {
            css.push(' ');
        }
        css.push_str(text);
        if !class {
            css.push(';');
        }
        first = false;
    }
    Ok(css)
}

fn positional_css_text<'b>(
    value: &'b Value<'_>,
    class: bool,
    limits: crate::library::CallLimits<'_>,
) -> Result<Cow<'b, str>> {
    use serde_json::Value as Json;
    Ok(match value {
        Value::Str(text) | Value::Html(text) => Cow::Borrowed(text),
        Value::Json(Json::String(text)) => Cow::Borrowed(text),
        Value::Bool(true) | Value::Json(Json::Bool(true)) => Cow::Borrowed("1"),
        Value::Bool(false) | Value::Null | Value::Json(Json::Bool(false) | Json::Null) => {
            Cow::Borrowed("")
        }
        Value::Float(number) => Cow::Owned(crate::attributes::php_float(*number)),
        Value::Json(Json::Number(number)) if !number.is_i64() => Cow::Owned(
            crate::attributes::php_float(number.as_f64().unwrap_or(f64::INFINITY)),
        ),
        Value::List(_) | Value::Map(_) | Value::Json(Json::Array(_) | Json::Object(_)) if class => {
            Cow::Borrowed("Array")
        }
        Value::Object(object)
            if class
                && (object.native_seq_len().is_some() || object.native_map_len().is_some()) =>
        {
            Cow::Borrowed("Array")
        }
        Value::Object(object) if let Some(value) = object.underlying() => {
            return positional_css_text(value, class, limits);
        }
        Value::Object(object) if let Some(text) = object.display_text() => Cow::Borrowed(text),
        _ => Cow::Owned(value.display_with_limits(limits)?),
    })
}
