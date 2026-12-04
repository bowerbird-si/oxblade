//! Anonymous component entry point. Class and dynamic dispatch belong here once registered.

mod attributes;

use crate::{
    ast::{AttributePart, Component, ComponentAttr, ComponentAttrKind, FieldDecl, Slot},
    attributes::{AttributeBag, AttributeValue},
    error::Result,
    eval::Evaluator,
    library::{fault, php_space, string},
    loader::{Loader, missing_view},
    span::Span,
    value::{Arg, Object, Value, ValueMap},
};

use super::{Buffer, Flow, Renderer, ViewState, directives::css_attribute};
use attributes::{Bag, attribute_value, value_from_attribute};

impl<'a, L: Loader> Renderer<'_, 'a, L> {
    pub(super) fn component(
        &mut self,
        component: &Component,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        out: &mut Buffer,
        span: Span,
    ) -> Result<Flow> {
        let source = self
            .env
            .loader
            .find_component(&component.name)?
            .ok_or_else(|| missing_view(&format!("<x-{}>", component.name)))?;
        let (bag, supplied) = self.component_attributes(&component.attributes, eval)?;
        self.slots.push(ValueMap::new());
        let captured = self.capture(&component.body, eval, state);
        let mut data = self.slots.pop().unwrap_or_default();
        let (capture, flow) = captured?;
        data.insert(
            "slot".into(),
            Value::object(SlotValue {
                html: capture.text.trim_matches(php_space).to_owned(),
                attributes: AttributeBag::default(),
            }),
        );
        data.insert("attributes".into(), Value::object(Bag(bag)));
        let rendered = self.view(source, eval.nested(data, true), Some(span), Some(supplied))?;
        self.append(out, rendered)?;
        Ok(flow)
    }

    pub(super) fn slot(
        &mut self,
        slot: &Slot,
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
        _out: &mut Buffer,
    ) -> Result<Flow> {
        let (mut attributes, values) = self.component_attributes(&slot.attributes, eval)?;
        let name = match &slot.name {
            Some(name) => name.clone(),
            None => string(
                values
                    .get("name")
                    .ok_or_else(|| fault("named slot requires a name"))?,
            )?
            .to_owned(),
        };
        attributes.offset_unset("name");
        let (capture, flow) = self.capture(&slot.body, eval, state)?;
        let slots = self
            .slots
            .last_mut()
            .ok_or_else(|| fault("slot outside a component invocation"))?;
        slots.insert(
            camel_case(&name),
            Value::object(SlotValue {
                html: capture.text.trim_matches(php_space).to_owned(),
                attributes,
            }),
        );
        Ok(flow)
    }

    pub(super) fn component_props(
        &self,
        declarations: &[FieldDecl],
        eval: &mut Evaluator<'a>,
        state: &mut ViewState<'a>,
    ) -> Result<()> {
        let mut attributes = eval
            .lookup("attributes")
            .and_then(|value| Bag::extract(&value).cloned())
            .unwrap_or_default();
        for field in declarations {
            let from_markup = state.props.as_ref().and_then(|values| {
                values
                    .iter()
                    .find(|(name, _)| camel_case(name) == camel_case(&field.name))
                    .map(|(_, value)| value.clone())
            });
            let kebab = kebab_case(&field.name);
            let forwarded = attributes
                .get(&field.name)
                .or_else(|| attributes.get(&kebab))
                .map(value_from_attribute);
            let value = match from_markup.or(forwarded) {
                Some(value) => value,
                None => {
                    if let Some(default) = &field.default {
                        eval.eval(default)?
                    } else {
                        Value::Null
                    }
                }
            };
            attributes.offset_unset(&field.name);
            attributes.offset_unset(&kebab);
            attributes.offset_unset(&camel_case(&field.name));
            eval.bind(field.name.clone(), value, false);
        }
        eval.bind("attributes".into(), Value::object(Bag(attributes)), false);
        Ok(())
    }

    fn component_attributes(
        &self,
        attributes: &[ComponentAttr],
        eval: &mut Evaluator<'a>,
    ) -> Result<(AttributeBag, ValueMap<'a>)> {
        let mut bag = AttributeBag::default();
        let mut supplied = ValueMap::new();
        let mut forwarded = AttributeBag::default();
        for attribute in attributes {
            let result = (|| {
                match &attribute.kind {
                    ComponentAttrKind::Literal { name, parts } => {
                        let text = self.attribute_parts(parts, eval)?;
                        bag.insert_literal(name, text.clone());
                        supplied.insert(name.clone(), Value::string(text));
                    }
                    ComponentAttrKind::Escaped {
                        name,
                        parts: Some(parts),
                    } => {
                        let text = self.attribute_parts(parts, eval)?;
                        bag.insert_literal(name, text);
                    }
                    ComponentAttrKind::Bound { name, value } => {
                        let value = eval.eval(value)?;
                        bag.insert_bound(name, attribute_value(&value)?);
                        supplied.insert(name.clone(), value);
                    }
                    ComponentAttrKind::Shorthand(name) => {
                        let value = eval
                            .lookup(name)
                            .ok_or_else(|| fault(format!("undefined variable `{name}`")))?;
                        bag.insert_bound(name, attribute_value(&value)?);
                        supplied.insert(name.clone(), value);
                    }
                    ComponentAttrKind::Bare(name)
                    | ComponentAttrKind::Escaped { name, parts: None } => {
                        bag.offset_set(name, AttributeValue::Bool(true));
                        supplied.insert(name.clone(), Value::Bool(true));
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
        let bag = if forwarded.all().is_empty() {
            bag
        } else {
            bag.forward(&forwarded)
                .map_err(|error| fault(error.to_string()))?
        };
        Ok((bag, supplied))
    }

    fn attribute_parts(&self, parts: &[AttributePart], eval: &mut Evaluator<'a>) -> Result<String> {
        let mut text = String::new();
        for part in parts {
            match part {
                AttributePart::Text(part) => text.push_str(part),
                AttributePart::Echo(kind, expr) => {
                    text.push_str(&self.echo(*kind, &eval.eval(expr)?)?)
                }
            }
        }
        Ok(text)
    }
}

fn camel_case(name: &str) -> String {
    let mut result = String::new();
    let mut upper = false;
    for ch in name.chars() {
        if matches!(ch, '-' | '_') {
            upper = true;
        } else if upper {
            result.extend(ch.to_uppercase());
            upper = false;
        } else {
            result.push(ch);
        }
    }
    result
}

fn kebab_case(name: &str) -> String {
    let mut result = String::new();
    for ch in name.chars() {
        if ch.is_uppercase() {
            if !result.is_empty() {
                result.push('-');
            }
            result.extend(ch.to_lowercase());
        } else if ch == '_' {
            result.push('-');
        } else {
            result.push(ch);
        }
    }
    result
}

#[derive(Debug)]
struct SlotValue {
    html: String,
    attributes: AttributeBag,
}

impl<'a> Object<'a> for SlotValue {
    fn type_name(&self) -> &'static str {
        "slot"
    }
    fn display(&self) -> Result<String> {
        Ok(self.html.clone())
    }
    fn is_trusted_html(&self) -> bool {
        true
    }

    fn field(&self, name: &str) -> Option<Value<'a>> {
        (name == "attributes").then(|| Value::object(Bag(self.attributes.clone())))
    }

    fn method(&self, name: &str, args: Vec<Arg<'a, '_>>) -> Option<Result<Value<'a>>> {
        if args.is_empty() {
            match name {
                "is_empty" => return Some(Ok(Value::Bool(self.html.is_empty()))),
                "is_not_empty" => return Some(Ok(Value::Bool(!self.html.is_empty()))),
                "to_html" => return Some(Ok(Value::html(self.html.clone()))),
                "has_actual_content" => {
                    return Some(Ok(Value::Bool(has_actual_content(&self.html))));
                }
                _ => {}
            }
        }
        crate::library::method(name, &Value::string(self.html.clone()), args)
    }

    fn json_kind(&self) -> crate::encode::JsonKind<'_> {
        use crate::encode::{ArrayKey, JsonKind, JsonValue};
        JsonKind::Object(Box::new(std::iter::once((
            ArrayKey::from("attributes"),
            &self.attributes as &dyn JsonValue,
        ))))
    }
}

fn has_actual_content(mut text: &str) -> bool {
    while let Some((before, comment)) = text.split_once("<!--") {
        if !before.trim_matches(php_space).is_empty() {
            return true;
        }
        let Some((_, rest)) = comment.split_once("-->") else {
            return true;
        };
        text = rest;
    }
    !text.trim_matches(php_space).is_empty()
}
