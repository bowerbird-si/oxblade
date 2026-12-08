//! Component registration, lifecycle, attributes and slot capture.

mod attributes;
mod decode;
mod registration;

pub use registration::*;

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashSet},
    rc::Rc,
    sync::Arc,
};

use crate::{
    ast::{
        AttributePart, BlockKind, Component, ComponentAttr, ComponentAttrKind, Expr, FieldDecl,
        Node, NodeKind, Slot,
    },
    attributes::{AttributeBag, AttributeValue},
    error::{Frame, LimitDiagnostic, Result},
    eval::Eval,
    library::{fault, key, php_space, string},
    loader::{Loader, Source, component_views, missing_view},
    span::Span,
    value::{Arg, Object, Value, ValueMap},
};

use super::{Buffer, Flow, Renderer, StackContext, ViewState, directives::css_attribute};
pub(crate) use attributes::{
    Bag, BagLimits, bag_entry_len, bind_attribute_bag, bind_attribute_bags_checked,
    bind_attribute_bags_infallible, is_unbound_attribute_bag,
};
#[cfg(all(test, feature = "check"))]
pub(crate) use attributes::{NATIVE_ATTRIBUTE_BAG_METHODS, UNIVERSAL_EVALUATOR_METHODS};
use attributes::{attribute_name, value_from_attribute};
#[cfg(feature = "check")]
pub(crate) use attributes::{is_native_attribute_bag_method, is_reserved_attribute_bag_method};

#[derive(Default)]
pub(super) struct Markup<'a> {
    bag: AttributeBag,
    supplied: ValueMap<'a>,
    literals: HashSet<String>,
}

pub(super) struct Incoming<'a> {
    values: Rc<ValueMap<'a>>,
    literals: HashSet<String>,
}

#[derive(Clone, Default)]
pub(super) struct SlotFrame<'a> {
    pub(super) normalized: ValueMap<'a>,
    pub(super) raw: Option<ValueMap<'a>>,
    pub(super) preserve_slots: bool,
}

#[derive(Clone)]
pub(super) enum Target {
    Anonymous(Rc<Source>, Option<String>),
    Legacy(Rc<Source>, Option<String>),
    Class(RegisteredComponent, String),
    Prefix(PrefixComponent, Arc<str>, usize, PrefixComponentOptions),
}

impl<'a, L: Loader> Renderer<'_, 'a, L> {
    pub(super) fn component<'p>(
        &mut self,
        component: &'p Component,
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<Flow> {
        self.component_inner(component, eval, state, out, span, true)
    }

    pub(super) fn component_without_tag<'p>(
        &mut self,
        component: &'p Component,
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<Flow> {
        self.component_inner(component, eval, state, out, span, false)
    }

    fn component_inner<'p>(
        &mut self,
        component: &'p Component,
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        out: &mut Buffer,
        span: Span,
        from_tag: bool,
    ) -> Result<Flow> {
        let ordinal = self.mount_ordinal(state, span);
        let (buffer, flow) = self.component_frame(&component.name, span, |renderer| {
            if renderer.structural_render.is_none()
                && ordinal.is_none()
                && let Some(result) = renderer.projected_component(component, eval, span)
            {
                return result.map(|buffer| (buffer, Flow::Normal));
            }
            let (target, markup, forwarded_keys, is_dynamic) =
                renderer.prepare_component(component, eval, from_tag)?;
            let mut default_source_name = None;
            let opener_tag = (from_tag && matches!(target, Target::Class(..) | Target::Prefix(..)))
                .then(|| {
                    let source_name = if let Some(stored) = state
                        .program
                        .and_then(|program| program.component_source_names.get(&span))
                    {
                        stored.as_ref()
                    } else {
                        default_source_name
                            .insert(format!("x-{}", component.name))
                            .as_str()
                    };
                    ComponentOpener::new(
                        &component.name,
                        source_name,
                        component.self_closing,
                        is_dynamic,
                    )
                });
            renderer.invoke_component(
                target,
                markup,
                &component.body,
                eval,
                state,
                (span, ordinal),
                (opener_tag, forwarded_keys.as_ref()),
            )
        })?;
        self.append(out, buffer)?;
        Ok(flow)
    }

    // Keep temporary AttributeBags out of recursive component_inner stack frames.
    #[inline(never)]
    fn prepare_component(
        &mut self,
        component: &Component,
        eval: &mut Eval<'a, '_>,
        from_tag: bool,
    ) -> Result<(Target, Markup<'a>, Option<BTreeSet<String>>, bool)> {
        let (mut markup, forwarded) = self.component_attributes(&component.attributes, eval)?;
        let is_dynamic = component.name == "dynamic-component";
        let name = if is_dynamic {
            let name = markup
                .supplied
                .shift_remove("component")
                .ok_or_else(|| fault("dynamic component requires a component name"))?;
            markup.bag.offset_unset("component");
            markup.literals.remove("component");
            Some(name)
        } else {
            None
        };
        let name = name
            .as_ref()
            .map(string)
            .transpose()?
            .unwrap_or(&component.name);
        let target = self.component_target(name)?;
        let record_forwarded = from_tag && matches!(target, Target::Class(..) | Target::Prefix(..));
        let forwarded_keys = if forwarded.all().is_empty() {
            record_forwarded.then(BTreeSet::new)
        } else if record_forwarded {
            let (merged, mut keys) = markup.bag.forward_recording(&forwarded, &self.budget)?;
            markup.bag = merged;
            if is_dynamic {
                markup.bag.offset_unset("component");
                keys.remove("component");
            }
            Some(keys)
        } else {
            markup.bag = markup
                .bag
                .forward(&forwarded)
                .map_err(|error| fault(error.to_string()))?;
            if is_dynamic {
                markup.bag.offset_unset("component");
            }
            None
        };
        Ok((target, markup, forwarded_keys, is_dynamic))
    }

    fn projected_component(
        &mut self,
        component: &Component,
        eval: &mut Eval<'a, '_>,
        span: Span,
    ) -> Option<Result<Buffer>> {
        if !component.body.is_empty()
            || component.name == "dynamic-component"
            || self.nesting >= 128
            || self.component_data.len() >= self.budget.limits().depth.min(128)
            || self.frames.len() >= self.budget.limits().depth.min(128)
            || !self.env.extensions.creators.is_empty()
            || !self.env.extensions.composers.is_empty()
            || eval.has_registered_methods()
        {
            return None;
        }
        let Target::Anonymous(source, _) = self.component_targets.get(&component.name)? else {
            return None;
        };
        let program = self.programs.get(source.as_ref())?.clone();
        let source = Rc::clone(source);
        let [
            Node {
                kind: NodeKind::Props(props),
                ..
            },
            body @ ..,
        ] = program.template.nodes.as_slice()
        else {
            return None;
        };
        fn bound_name(attribute: &ComponentAttr) -> Option<&str> {
            match &attribute.kind {
                ComponentAttrKind::Bound { name, .. } => Some(name),
                _ => None,
            }
        }
        if !program.projected_component
            || self.structural_effects(Some(&program))
            || props.len() != component.attributes.len()
            || !props.iter().all(|prop| {
                component
                    .attributes
                    .iter()
                    .any(|attr| bound_name(attr) == Some(prop.name.as_str()))
            })
        {
            return None;
        }
        let mut values = std::mem::take(&mut self.projected_values);
        let attributes = &component.attributes;
        let result = (|| {
            for attr in attributes {
                let ComponentAttrKind::Bound { value, .. } = &attr.kind else {
                    return Err(fault("invalid projected component attribute"));
                };
                let value = eval.eval(value)?;
                // Converting an object or collection can fail or call an object hook.
                // Primitive conversions only produce the attribute bag's unused text.
                if !value.is_marked_html()
                    && !matches!(&value, Value::Object(object) if object.template_closure().is_some())
                    && matches!(
                        value,
                        Value::Object(_)
                            | Value::List(_)
                            | Value::Map(_)
                            | Value::Json(
                                serde_json::Value::Object(_) | serde_json::Value::Array(_)
                            )
                    )
                {
                    BagLimits::new(eval)
                        .value(&value)
                        .map_err(|error| super::at(error, attr.span))?;
                }
                values.push(value);
            }

            let mut out = self.buffers.pop().unwrap_or_default();
            let result = self.read_nodes(
                body,
                &|name| {
                    Ok(attributes.iter().zip(&values).find_map(|(attr, value)| {
                        (bound_name(attr) == Some(name))
                            .then_some(std::borrow::Cow::Borrowed(value))
                    }))
                },
                &mut out,
                self.nesting,
            );
            if let Err(mut error) = result {
                if error.chain.is_empty() {
                    error.chain.clone_from(&self.frames);
                    error.chain.push(Frame {
                        name: source.name.clone(),
                        span: Some(span),
                    });
                }
                return Err(error);
            }
            out.trim_view(&self.budget)?;
            Ok(out)
        })();
        values.clear();
        self.projected_values = values;
        Some(result)
    }

    fn component_target(&mut self, name: &str) -> Result<Target> {
        if let Some(target) = self.component_targets.get(name) {
            return Ok(target.clone());
        }
        let target = self.resolve_component(name)?;
        if !matches!(target, Target::Prefix(..)) {
            self.component_targets
                .insert(name.to_owned(), target.clone());
        }
        Ok(target)
    }

    fn resolve_component(&self, name: &str) -> Result<Target> {
        if let Some(alias) = self.env.component_aliases.get(name) {
            if let Some(class) = self.env.components.get(alias) {
                return Ok(Target::Class(class.clone(), alias.clone()));
            }
            return self
                .env
                .loader
                .load(alias)
                .map(Rc::new)
                .map(|source| Target::Anonymous(source, Some(alias.clone())));
        }
        if let Some(class) = self.env.components.get(name) {
            return Ok(Target::Class(class.clone(), name.to_owned()));
        }
        if let Some((entry, suffix_start)) = self.env.prefix_component(name) {
            return Ok(Target::Prefix(
                Arc::clone(&entry.render),
                name.into(),
                suffix_start,
                entry.options,
            ));
        }
        if let Some((namespace, local)) = name.split_once("::") {
            for view in component_views(&format!("{namespace}::components.{local}")) {
                if let Some(source) = self.env.loader.find(&view)? {
                    return Ok(Target::Anonymous(Rc::new(source), Some(view)));
                }
            }
            if let Some(directory) = self.env.anonymous_component_namespaces.get(namespace) {
                for view in component_views(local) {
                    let logical = view.strip_prefix("components.").unwrap_or(&view);
                    let key = format!("{directory}.{logical}");
                    if let Some(source) = self.env.loader.find(&key)? {
                        return Ok(Target::Anonymous(Rc::new(source), Some(key)));
                    }
                }
            }
        }
        if let Some(source) = self.env.loader.find_component(name)? {
            // This hook returns a diagnostic source, not the winning lookup key.
            return Ok(Target::Anonymous(Rc::new(source), None));
        }
        Err(missing_view(name))
    }

    fn component_frame<T>(
        &mut self,
        name: &str,
        span: Span,
        run: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        run(self).map_err(|mut error| {
            if error.chain.is_empty() {
                error.chain.clone_from(&self.frames);
            }
            error.chain.insert(
                self.frames.len().min(error.chain.len()),
                Frame {
                    name: name.to_owned(),
                    span: Some(span),
                },
            );
            error
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn invoke_component<'p, 'o>(
        &mut self,
        target: Target,
        mut markup: Markup<'a>,
        body: &'p [Node],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        (span, ordinal): (Span, Option<u32>),
        (opener_tag, forwarded_keys): (Option<ComponentOpener<'o>>, Option<&'o BTreeSet<String>>),
    ) -> Result<(Buffer, Flow)> {
        if self.component_data.len() >= self.budget.limits().depth.min(128) {
            return Err(LimitDiagnostic::ComponentDepth.error(span));
        }
        let class = if let Target::Class(registration, _) = &target {
            let input = markup.take_props(registration);
            let Some(mut instance) =
                (registration.registration.construct)(input, &self.env.component_services)?
            else {
                return Ok((Buffer::default(), Flow::Normal));
            };
            let result = instance.with_attributes(&mut markup.bag);
            markup.bag.check_data_depth()?;
            result?;
            Some(instance)
        } else {
            None
        };
        let selected = match &target {
            Target::Prefix(_, name, _, _) => self
                .env
                .directives
                .compile_config
                .keys()
                .is_some_and(|config| config.selected_prefix(name)),
            _ => false,
        };
        if !selected && !matches!(target, Target::Legacy(..)) && state.directive_source.is_some() {
            self.structural_bag(&markup.bag, state, span)?;
        }
        let mut incoming = ValueMap::new();
        for (name, value) in markup.bag.all() {
            let value = markup
                .supplied
                .get(name)
                .cloned()
                .unwrap_or_else(|| value_from_attribute(value));
            incoming.insert(snake_case(name).into_owned(), value);
        }
        for (name, value) in &markup.supplied {
            let normalized = snake_case(name);
            if let Some(binding) = incoming.get_mut(normalized.as_ref()) {
                *binding = value.clone();
            } else {
                incoming.insert(normalized.into_owned(), value.clone());
            }
        }

        let incoming = Rc::new(incoming);
        let mut data = if let Some(instance) = &class {
            instance.data()?
        } else if matches!(target, Target::Prefix(..)) {
            incoming.as_ref().clone()
        } else {
            ValueMap::new()
        };
        let bag = if class.is_some() || matches!(target, Target::Prefix(..)) {
            markup.bag.clone()
        } else {
            std::mem::take(&mut markup.bag)
        };
        data.insert(
            crate::implicit::ATTRIBUTES.into(),
            Value::object(Bag(bag, BagLimits::new(eval))),
        );
        self.component_data.push(Incoming {
            values: Rc::clone(&incoming),
            literals: markup
                .literals
                .iter()
                .map(|name| snake_case(name).into_owned())
                .collect(),
        });
        let preserve_slots = matches!(
            target,
            Target::Prefix(_, _, _, options) if options.preserves_slots()
        );
        let result = (|| {
            self.slots.push(SlotFrame {
                normalized: ValueMap::new(),
                raw: preserve_slots.then(ValueMap::new),
                preserve_slots,
            });
            let mut captured = Buffer::default();
            let component = class
                .as_ref()
                .map(|instance| instance.receiver(data.clone()));
            let flow = eval.with_component_binding(component, |eval| {
                self.without_smart_keys(|renderer| renderer.nodes(body, eval, state, &mut captured))
            });
            let slot_frame = self.slots.pop().unwrap_or_default();
            let mut slots = slot_frame.normalized;
            let mut raw_slots = slot_frame.raw;
            let flow = flow?;
            if flow == Flow::CompleteRegion {
                return Ok((Buffer::default(), flow));
            }

            let plain_text = self.env.plain_text;
            let default = slot_value(
                captured,
                AttributeBag::default(),
                eval,
                &self.budget,
                !plain_text,
                preserve_slots,
            )?;
            let had_named_default = raw_slots.as_ref().map_or_else(
                || slots.contains_key(crate::implicit::SLOT),
                |raw| raw.contains_key(crate::implicit::SLOT),
            );
            data.insert(crate::implicit::SLOT.into(), default.clone());
            if let Some(raw) = &mut raw_slots {
                raw.entry(crate::implicit::SLOT.into())
                    .or_insert_with(|| default.clone());
            }
            if class.is_some() || matches!(target, Target::Prefix(..)) {
                slots
                    .entry(crate::implicit::SLOT.into())
                    .or_insert_with(|| default.clone());
                data.extend(slots.clone());
            } else {
                data.extend(std::mem::take(&mut slots));
            }
            let effective = if class.is_some() || matches!(target, Target::Prefix(..)) {
                self.callback_request_owner(self.region_state.is_some())?
                    .cloned()
            } else {
                None
            };
            let request = effective.as_deref().unwrap_or(self.request);
            let opener = state.directive_source.map(|source| (source, span.start));
            let buffer = match (target, class) {
                (Target::Anonymous(source, key) | Target::Legacy(source, key), None) => eval
                    .with_component_view(data, incoming, |eval| {
                        self.named_view_at(
                            &source.name,
                            key.as_deref(),
                            &source,
                            eval,
                            Some(span),
                            Some(markup),
                        )
                    })?,
                (Target::Class(_, component_name), Some(instance)) => {
                    let structural = self.structural_snapshot()?;
                    let component_slots = ComponentSlots {
                        slots: &slots,
                        raw_slots: None,
                        default_slot: &default,
                        had_named_default,
                    };
                    let context = ComponentContext::new(
                        &markup.bag,
                        &data,
                        component_slots,
                        &self.env.component_services,
                        self.stack_context(1),
                        request,
                        ComponentOrigin {
                            opener,
                            opener_tag,
                            forwarded_keys,
                            plain_text,
                            mount: None,
                            structural: structural.as_deref(),
                        },
                    );
                    for (field, value) in instance.view_data(&context)? {
                        if data.contains_key(&field) {
                            return Err(fault(format!(
                                "component view field `{field}` shadows a prop or slot"
                            )));
                        }
                        data.insert(field, value);
                    }
                    let services = &self.env.component_services;
                    let structural = self.structural_snapshot()?;
                    self.render_registered_component(
                        &component_name,
                        eval,
                        data,
                        span,
                        |data, output, stacks| {
                            let context = ComponentContext::new(
                                &markup.bag,
                                data,
                                component_slots,
                                services,
                                stacks,
                                request,
                                ComponentOrigin {
                                    opener,
                                    opener_tag,
                                    forwarded_keys,
                                    plain_text,
                                    mount: None,
                                    structural: structural.as_deref(),
                                },
                            );
                            instance.render(&context, output)
                        },
                    )?
                }
                (Target::Prefix(render, name, suffix_start, _), None) => {
                    let services = &self.env.component_services;
                    let structural = self.structural_snapshot()?;
                    let component_slots = ComponentSlots {
                        slots: &slots,
                        raw_slots: raw_slots.as_ref(),
                        default_slot: &default,
                        had_named_default,
                    };
                    self.render_registered_component(
                        &name,
                        eval,
                        data,
                        span,
                        |data, output, stacks| {
                            let context = ComponentContext::new(
                                &markup.bag,
                                data,
                                component_slots,
                                services,
                                stacks,
                                request,
                                ComponentOrigin {
                                    opener,
                                    opener_tag,
                                    forwarded_keys,
                                    plain_text,
                                    mount: state.mount_site(ordinal),
                                    structural: structural.as_deref(),
                                },
                            );
                            render(&name, &name[suffix_start..], &context, output)
                                .map(ComponentRender::from)
                        },
                    )?
                }
                _ => return Err(fault("component target and instance disagree")),
            };
            Ok((buffer, flow))
        })();
        self.component_data.pop();
        result
    }

    fn render_registered_component(
        &mut self,
        name: &str,
        eval: &mut Eval<'a, '_>,
        data: ValueMap<'a>,
        span: Span,
        render: impl FnOnce(&ValueMap<'a>, &mut Output, StackContext<'_>) -> Result<ComponentRender>,
    ) -> Result<Buffer> {
        let work_limit = self
            .marker_config
            .is_some()
            .then(|| self.budget.remaining_work());
        let mut output = Output::new(self.budget.remaining_output(), work_limit);
        let stacks = self.stack_context(1);
        let rendered = render(&data, &mut output, stacks);
        self.budget.charge_work(output.site_work())?;
        let (source, key) = match rendered? {
            ComponentRender::View(view) => (self.env.loader.load(&view)?, Some(view)),
            ComponentRender::Template(template) => {
                (Source::new(format!("<component {name}>"), template), None)
            }
            ComponentRender::Direct => return output.finish(),
        };
        eval.with_view(data, true, |eval| {
            self.named_view_at(
                &source.name,
                key.as_deref(),
                &source,
                eval,
                Some(span),
                None,
            )
        })
    }

    pub(super) fn legacy_component<'p>(
        &mut self,
        kind: &BlockKind,
        args: &[Expr],
        body: &'p [Node],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        span: Span,
    ) -> Result<(Buffer, Flow)> {
        let names = eval.eval(
            args.first()
                .ok_or_else(|| fault("component requires a view"))?,
        )?;
        let (source, loader_key) = if *kind == BlockKind::ComponentFirst {
            let mut found = None;
            for (_, name) in eval.entries(&names)? {
                let key = string(&name)?;
                if let Some(source) = self.env.loader.find(key)? {
                    found = Some((source, key.to_owned()));
                    break;
                }
            }
            found.ok_or_else(|| missing_view("@componentFirst"))?
        } else {
            let key = string(&names)?;
            (self.env.loader.load(key)?, key.to_owned())
        };
        let mut markup = Markup::default();
        if let Some(data) = args.get(1) {
            let data = eval.eval(data)?;
            for (name, value) in eval.entries(&data)? {
                markup.supplied.insert(key(&name)?, value);
            }
            if let Some(attributes) = markup.supplied.shift_remove("attributes") {
                markup.bag = BagLimits::new(eval).replacement_bag(&attributes)?;
            }
        }
        let name = format!("@component({})", source.name);
        self.component_frame(&name, span, |renderer| {
            renderer.invoke_component(
                Target::Legacy(Rc::new(source), Some(loader_key)),
                markup,
                body,
                eval,
                state,
                (span, None),
                (None, None),
            )
        })
    }

    pub(super) fn slot<'p>(
        &mut self,
        slot: &'p Slot,
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
        _out: &mut Buffer,
    ) -> Result<Flow> {
        let mut markup = self.slot_attributes(&slot.attributes, eval)?;
        let name = match &slot.name {
            Some(name) => name.clone(),
            None => string(
                markup
                    .supplied
                    .get("name")
                    .ok_or_else(|| fault("named slot requires a name"))?,
            )?
            .to_owned(),
        };
        if slot.name.is_none() {
            markup.bag.offset_unset("name");
        }
        self.capture_slot(&name, markup.bag, &slot.body, eval, state)
    }

    pub(super) fn legacy_slot<'p>(
        &mut self,
        args: &[Expr],
        body: &'p [Node],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
    ) -> Result<Flow> {
        let name = self.name_arg(args.first(), eval)?;
        let content = args.get(1).map(|expr| eval.eval(expr)).transpose()?;
        if let Some(value) = content.filter(|value| args.len() == 2 || !value.is_null()) {
            self.store_slot(&name, value)?;
            return Ok(Flow::Normal);
        }
        let attributes = args
            .get(2)
            .map(|expr| eval.eval(expr))
            .transpose()?
            .as_ref()
            .map(|value| BagLimits::new(eval).replacement_bag(value))
            .transpose()?
            .unwrap_or_default();
        self.capture_slot(&name, attributes, body, eval, state)
    }

    fn capture_slot<'p>(
        &mut self,
        name: &str,
        attributes: AttributeBag,
        body: &'p [Node],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, 'p>,
    ) -> Result<Flow> {
        let mut captured = Buffer::default();
        let flow =
            self.without_smart_keys(|renderer| renderer.nodes(body, eval, state, &mut captured))?;
        if flow == Flow::CompleteRegion {
            return Ok(flow);
        }
        let preserve_slots = self.slots.last().is_some_and(|frame| frame.preserve_slots);
        let value = slot_value(
            captured,
            attributes,
            eval,
            &self.budget,
            !self.env.plain_text,
            preserve_slots,
        )?;
        self.store_slot(name, value)?;
        Ok(flow)
    }

    fn store_slot(&mut self, name: &str, value: Value<'a>) -> Result<()> {
        let frame = self
            .slots
            .last_mut()
            .ok_or_else(|| fault("slot outside a component invocation"))?;
        if let Some(raw) = &mut frame.raw {
            raw.insert(name.to_owned(), value.clone());
        }
        frame
            .normalized
            .insert(snake_case(name).into_owned(), value);
        Ok(())
    }

    pub(super) fn component_aware(
        &self,
        declarations: &[FieldDecl],
        eval: &mut Eval<'a, '_>,
    ) -> Result<()> {
        for field in declarations {
            let name = snake_case(&field.name);
            let supplied = self.component_data.iter().rev().find_map(|data| {
                data.values
                    .get(name.as_ref())
                    .map(|value| (value.clone(), data.literals.contains(name.as_ref())))
            });
            let value = match supplied {
                Some((value, true)) => decode::coerce_declared(value, field.ty.as_deref())?,
                Some((value, false)) => value,
                None => field_default(field, eval)?,
            };
            let value = match &field.ty {
                Some(ty) => eval.typed_receiver(ty, value)?,
                None => value,
            };
            eval.bind(field.name.clone(), value, false);
        }
        Ok(())
    }

    pub(super) fn component_props(
        &self,
        declarations: &[FieldDecl],
        eval: &mut Eval<'a, '_>,
        state: &mut ViewState<'a, '_>,
    ) -> Result<()> {
        let bag = eval.lookup("attributes");
        let mut removed = Vec::new();
        for field in declarations {
            let normalized = snake_case(&field.name);
            let existing = eval
                .lookup(&normalized)
                .filter(|value| !value.is_null() || field.default.is_none());
            let value = match existing {
                Some(value) => {
                    if state.props.as_ref().is_some_and(|markup| {
                        markup
                            .literals
                            .iter()
                            .any(|name| snake_case(name) == normalized)
                            && markup.supplied.iter().any(|(name, supplied)| {
                                snake_case(name) == normalized
                                    && supplied.as_str() == value.as_str()
                            })
                    }) {
                        decode::coerce_declared(value, field.ty.as_deref())?
                    } else {
                        value
                    }
                }
                None => field_default(field, eval)?,
            };
            removed.push(normalized);
            let value = match &field.ty {
                Some(ty) => eval.typed_receiver(ty, value)?,
                None => value,
            };
            eval.bind(field.name.clone(), value, false);
        }
        let attributes = bag
            .as_ref()
            .and_then(Bag::extract)
            .map(|bag| bag.filter(|_, name| !removed.contains(&snake_case(name))))
            .unwrap_or_default();
        eval.bind(
            crate::implicit::ATTRIBUTES.into(),
            Value::object(Bag(attributes, BagLimits::new(eval))),
            false,
        );
        Ok(())
    }

    fn component_attributes(
        &self,
        attributes: &[ComponentAttr],
        eval: &mut Eval<'a, '_>,
    ) -> Result<(Markup<'a>, AttributeBag)> {
        let mut bag = AttributeBag::default();
        let mut supplied = ValueMap::new();
        let mut literals = HashSet::new();
        let mut forwarded = AttributeBag::default();
        for attribute in attributes {
            let result = (|| {
                match &attribute.kind {
                    ComponentAttrKind::Literal { name, parts } => {
                        let (rendered, supplied_text) = self.attribute_parts(parts, eval)?;
                        bag.insert_literal(attribute_name(name)?, rendered);
                        supplied.insert(name.clone(), Value::string(supplied_text));
                        literals.insert(name.clone());
                    }
                    ComponentAttrKind::Escaped {
                        name,
                        parts: Some(parts),
                    } => {
                        let (rendered, _) = self.attribute_parts(parts, eval)?;
                        bag.insert_literal(attribute_name(name)?, rendered);
                    }
                    ComponentAttrKind::Bound { name, value } if name == "attributes" => {
                        let value = eval.eval(value)?;
                        let parent = Bag::extract(&value)
                            .ok_or_else(|| fault("bound attributes require an attribute bag"))?;
                        forwarded = forwarded
                            .forward(parent)
                            .map_err(|error| fault(error.to_string()))?;
                    }
                    ComponentAttrKind::Bound { name, value } => {
                        let value = eval.eval(value)?;
                        let attr_name = attribute_name(name)?;
                        if !matches!(&value, Value::Object(object) if object.template_closure().is_some())
                        {
                            bag.insert_bound(attr_name, BagLimits::new(eval).value(&value)?);
                        }
                        literals.remove(name);
                        supplied.insert(name.clone(), value);
                    }
                    ComponentAttrKind::Shorthand(name) => {
                        let value = eval
                            .lookup(name)
                            .ok_or_else(|| fault(format!("undefined variable `{name}`")))?;
                        let attr_name = attribute_name(name)?;
                        if !matches!(&value, Value::Object(object) if object.template_closure().is_some())
                        {
                            bag.insert_bound(attr_name, BagLimits::new(eval).value(&value)?);
                        }
                        literals.remove(name);
                        supplied.insert(name.clone(), value);
                    }
                    ComponentAttrKind::Bare(name)
                    | ComponentAttrKind::Escaped { name, parts: None } => {
                        bag.offset_set(attribute_name(name)?, AttributeValue::Bool(true));
                        if matches!(attribute.kind, ComponentAttrKind::Bare(_)) {
                            literals.remove(name);
                            supplied.insert(name.clone(), Value::Bool(true));
                        }
                    }
                    ComponentAttrKind::Spread(expr) => {
                        let value = eval.eval(expr)?;
                        let parent = Bag::extract(&value)
                            .ok_or_else(|| fault("component spread requires an attribute bag"))?;
                        forwarded = forwarded
                            .forward(parent)
                            .map_err(|error| fault(error.to_string()))?;
                    }
                    ComponentAttrKind::Class(expr) | ComponentAttrKind::Style(expr) => {
                        let class = matches!(attribute.kind, ComponentAttrKind::Class(_));
                        let value = css_attribute(eval, expr, class, false)?;
                        bag.insert_bound(
                            if class { "class" } else { "style" },
                            AttributeValue::Text(value),
                        );
                    }
                }
                Ok(())
            })();
            result.map_err(|error| crate::eval::at(error, attribute.span))?;
        }
        Ok((
            Markup {
                bag,
                supplied,
                literals,
            },
            forwarded,
        ))
    }

    // Keep temporary AttributeBags out of recursive slot stack frames.
    #[inline(never)]
    fn slot_attributes(
        &self,
        attributes: &[ComponentAttr],
        eval: &mut Eval<'a, '_>,
    ) -> Result<Markup<'a>> {
        let (mut markup, forwarded) = self.component_attributes(attributes, eval)?;
        if !forwarded.all().is_empty() {
            markup.bag = markup
                .bag
                .forward(&forwarded)
                .map_err(|error| fault(error.to_string()))?;
        }
        Ok(markup)
    }

    fn attribute_parts(
        &self,
        parts: &[AttributePart],
        eval: &mut Eval<'a, '_>,
    ) -> Result<(String, String)> {
        let mut rendered = String::new();
        let mut supplied = String::new();
        for part in parts {
            match part {
                AttributePart::Text(part) => {
                    eval.check_value_bytes(rendered.len().checked_add(part.len()))?;
                    rendered.push_str(part);
                    supplied.push_str(part);
                }
                AttributePart::Echo(kind, expr) => {
                    let value = eval.eval(expr)?;
                    let passthrough = value.is_trusted_html() || value.is_null();
                    if !passthrough && *kind == crate::ast::EchoKind::Raw {
                        return Err(fault("raw echo requires trusted HTML"));
                    }
                    let text = value.as_str().map_or_else(
                        || value.display().map(Cow::Owned),
                        |text| Ok(Cow::Borrowed(text)),
                    )?;
                    eval.check_value_bytes(supplied.len().checked_add(text.len()))?;
                    supplied.push_str(&text);
                    let mut push = |part: &str| {
                        eval.check_value_bytes(rendered.len().checked_add(part.len()))?;
                        rendered.push_str(part);
                        Ok(())
                    };
                    if passthrough || self.env.plain_text {
                        push(&text)?;
                    } else {
                        let double_encode =
                            *kind == crate::ast::EchoKind::Legacy || self.env.options.double_encode;
                        crate::encode::escape_parts(&text, double_encode, &mut push)?;
                    }
                }
            }
        }
        Ok((rendered, supplied))
    }
}

struct SlotValue {
    content: String,
    trimmed: std::ops::Range<usize>,
    trusted_html: bool,
    attributes: AttributeBag,
    attribute_limits: BagLimits,
    markers: Option<Box<crate::render::marked::MarkerLedger>>,
}

impl SlotValue {
    fn trimmed_str(&self) -> &str {
        &self.content[self.trimmed.clone()]
    }

    fn has_untrimmed(&self) -> bool {
        self.trimmed.start != 0 || self.trimmed.end != self.content.len()
    }
}

impl std::fmt::Debug for SlotValue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SlotValue")
            .field("content", &self.trimmed_str())
            .field("trusted_html", &self.trusted_html)
            .field("attributes", &self.attributes)
            .field("attribute_limits", &self.attribute_limits)
            .finish()
    }
}

pub(super) fn extract_marked_slot<'b>(
    value: &'b Value<'_>,
    budget: &crate::engine::RenderBudget,
) -> Result<Option<(&'b str, Cow<'b, crate::render::marked::MarkerLedger>)>> {
    let Value::Object(object) = value else {
        return Ok(None);
    };
    let Some(slot) = object
        .as_any()
        .and_then(|any| any.downcast_ref::<SlotValue>())
    else {
        return Ok(None);
    };
    if !slot.trusted_html {
        return Ok(None);
    }
    let Some(ledger) = slot.markers.as_deref() else {
        return Ok(None);
    };
    if !slot.has_untrimmed() {
        return Ok(Some((&slot.content, Cow::Borrowed(ledger))));
    }
    ledger.charge_copy_work(budget)?;
    let mut trimmed = ledger.clone();
    trimmed.trim_both(&slot.content, slot.trimmed.start, slot.trimmed.end, budget)?;
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some((slot.trimmed_str(), Cow::Owned(trimmed))))
}

pub(super) fn slot_parts<'b>(
    value: &'b Value<'_>,
) -> Option<(
    &'b str,
    bool,
    Option<&'b crate::render::marked::MarkerLedger>,
)> {
    if let Value::Object(object) = value
        && let Some(slot) = object
            .as_any()
            .and_then(|any| any.downcast_ref::<SlotValue>())
    {
        return Some((&slot.content, slot.trusted_html, slot.markers.as_deref()));
    }
    if let Some((content, ledger)) = crate::render::marked::extract_marked_html(value) {
        return Some((content, true, Some(ledger)));
    }
    if let Value::Html(html) = value {
        return Some((html.as_ref(), true, None));
    }
    None
}

impl<'a> Object<'a> for SlotValue {
    fn type_name(&self) -> &'static str {
        "slot"
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn display(&self) -> Result<String> {
        Ok(self.trimmed_str().to_owned())
    }
    fn display_text(&self) -> Option<&str> {
        Some(self.trimmed_str())
    }
    fn is_trusted_html(&self) -> bool {
        self.trusted_html
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        (name == "attributes")
            .then(|| Value::object(Bag(self.attributes.clone(), self.attribute_limits.clone())))
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        self.method_with_limits(name, args, Default::default())
    }

    fn method_with_limits(
        &self,
        name: &str,
        mut args: Vec<Arg<'a, '_>>,
        limits: crate::library::CallLimits<'_>,
    ) -> Option<Result<Value<'a>>> {
        let content = self.trimmed_str();
        if let ("has_actual_content", [Arg::Closure(callback)]) = (name, args.as_mut_slice()) {
            if let Err(error) = limits.charge_work(content.len()) {
                return Some(Err(error));
            }
            return Some(
                callback
                    .call(&[Value::string(content.to_owned())])
                    .map(|result| Value::Bool(result.as_str() != Some(""))),
            );
        }
        if args.is_empty() {
            match name {
                "is_empty" => return Some(Ok(Value::Bool(content.is_empty()))),
                "is_not_empty" => return Some(Ok(Value::Bool(!content.is_empty()))),
                "to_html" if self.trusted_html => {
                    return Some(
                        limits
                            .charge_work(content.len())
                            .map(|()| Value::html(content.to_owned())),
                    );
                }
                "to_html" => return Some(Err(fault("a plain-text slot is not trusted HTML"))),
                "len" => return Some(Ok(Value::Int(content.len() as i64))),
                "has_actual_content" => {
                    return Some(has_actual_content(content, limits).map(Value::Bool));
                }
                _ => {}
            }
        }
        if let Err(error) = limits.charge_work(content.len()) {
            return Some(Err(error));
        }
        crate::library::method_with_limits(
            name,
            &Value::string(content.to_owned()),
            args,
            limits.work_only(),
        )
    }

    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        use crate::encode::{ArrayKey, JsonKind, JsonValue};
        JsonKind::Object(Box::new(std::iter::once((
            ArrayKey::from("attributes"),
            &self.attributes as &dyn JsonValue,
        ))))
    }
}

fn has_actual_content(mut text: &str, limits: crate::library::CallLimits<'_>) -> Result<bool> {
    use crate::library::text_work;
    loop {
        let mut start = 0;
        for byte in text.bytes() {
            limits.charge_work(1)?;
            if !php_space(char::from(byte)) {
                break;
            }
            start += 1;
        }
        text = &text[start..];
        if text.is_empty() {
            return Ok(false);
        }
        if !text_work::affix(text, "<!--", false, limits)? {
            return Ok(true);
        }
        let comment = &text[4..];
        let Some(end) = text_work::find(comment, "-->", limits)? else {
            return Ok(true);
        };
        text = &comment[end + 3..];
    }
}

fn field_default<'a>(field: &FieldDecl, eval: &mut Eval<'a, '_>) -> Result<Value<'a>> {
    field
        .default
        .as_ref()
        .map_or(Ok(Value::Null), |expr| eval.eval(expr))
}

fn slot_value<'a>(
    mut buffer: Buffer,
    attributes: AttributeBag,
    eval: &Eval<'_, '_>,
    budget: &crate::engine::RenderBudget,
    trusted_html: bool,
    preserve_untrimmed: bool,
) -> Result<Value<'a>> {
    let end = buffer.text.trim_end_matches(php_space).len();
    let start = if end == 0 {
        0
    } else {
        buffer.text.len() - buffer.text.trim_start_matches(php_space).len()
    };
    let trimmed = if preserve_untrimmed {
        if let Some(ledger) = &mut buffer.markers {
            ledger.strip_parents();
            if ledger.is_empty() {
                buffer.markers = None;
            }
        }
        start..end
    } else {
        if let Some(ledger) = &mut buffer.markers {
            ledger.strip_parents();
            ledger.trim_both(&buffer.text, start, end, budget)?;
            if ledger.is_empty() {
                buffer.markers = None;
            }
        }
        buffer.text.truncate(end);
        if start < end && start != 0 {
            buffer.text.drain(..start);
        }
        0..buffer.text.len()
    };
    Ok(Value::object(SlotValue {
        content: buffer.text,
        trimmed,
        trusted_html,
        attributes,
        attribute_limits: BagLimits::new(eval),
        markers: buffer.markers,
    }))
}

pub(super) fn snake_case(name: &str) -> Cow<'_, str> {
    if name
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && !name.starts_with('_')
        && !name.contains("__")
    {
        return Cow::Borrowed(name);
    }
    let mut result = String::with_capacity(name.len());
    let mut previous_lowercase = false;
    for ch in name.chars() {
        if matches!(ch, '-' | '_' | ' ') {
            if !result.is_empty() && !result.ends_with('_') {
                result.push('_');
            }
        } else {
            if ch.is_uppercase() && previous_lowercase {
                result.push('_');
            }
            result.extend(ch.to_lowercase());
        }
        previous_lowercase = ch.is_lowercase() || ch.is_ascii_digit();
    }
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        engine::{Environment, RequestContext},
        loader::MemoryLoader,
    };

    #[test]
    fn distinct_dynamic_prefix_targets_are_not_cached() -> Result<()> {
        let views = MemoryLoader::new().view(
            "page",
            r#"@foreach(name in names)<x-dynamic-component :component="name" />@endforeach"#,
        );
        let env = Environment::builder(views)
            .component_prefix("icon", |_, _, _, _| Ok(PrefixComponentRender::Direct))
            .build();
        let data = ValueMap::from_iter([(
            "names".into(),
            Value::List(
                (0..1024)
                    .map(|id| Value::string(format!("icon-{id}")))
                    .collect(),
            ),
        )]);
        let request = RequestContext::default();
        let mut renderer = Renderer::new(&env, &request);
        let mut eval = env.evaluator([data], &request, renderer.budget.clone());
        let source = env.loader.load("page")?;
        assert!(
            renderer
                .view(&source, &mut eval, None, None)?
                .text
                .is_empty()
        );
        assert_eq!(renderer.component_targets.len(), 0);
        Ok(())
    }
}
