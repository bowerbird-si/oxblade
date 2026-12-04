use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, quote, quote_spanned};
use serde_derive_internals::{
    Ctxt, Derive,
    ast::{Container, Data, Field, Style, Variant},
    attr::{Default, Name, TagType},
};
use syn::{
    Attribute, DeriveInput, Generics, Ident, LitStr, Meta, Token, Type, TypePath,
    ext::IdentExt,
    parse_quote_spanned,
    punctuated::Punctuated,
    spanned::Spanned,
    visit::{self, Visit},
};

use crate::{linked_type, source};

const TRUST_KEY: &str = "__oxblade_trust";

#[derive(Default)]
struct Override {
    ty: Option<Type>,
    display: Option<LitStr>,
}

impl Override {
    fn parse(attrs: &[Attribute]) -> syn::Result<Self> {
        let mut options = Self::default();
        for attr in attrs.iter().filter(|attr| attr.path().is_ident("shape")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("as") {
                    if options.ty.is_some() {
                        return Err(meta.error("duplicate shape type override"));
                    }
                    options.ty = Some(meta.value()?.parse()?);
                } else if meta.path.is_ident("display") {
                    if options.display.is_some() {
                        return Err(meta.error("duplicate shape display name"));
                    }
                    options.display = Some(meta.value()?.parse()?);
                } else {
                    return Err(meta.error("expected `as = Type` or `display = \"name\"`"));
                }
                Ok(())
            })?;
        }
        Ok(options)
    }

    fn displayed(&self, cx: &Context<'_>, desc: TokenStream) -> TokenStream {
        match &self.display {
            Some(name) => {
                let engine = cx.engine;
                quote!(#engine::shape::__private::display(#desc, #name))
            }
            None => desc,
        }
    }
}

#[derive(Clone, Copy)]
enum Site {
    Container,
    Variant,
    Field,
}

impl Site {
    fn supports(self, attr: &str) -> bool {
        match self {
            Self::Container => matches!(
                attr,
                "rename"
                    | "rename_all"
                    | "rename_all_fields"
                    | "transparent"
                    | "default"
                    | "tag"
                    | "content"
                    | "untagged"
            ),
            Self::Variant => matches!(
                attr,
                "rename"
                    | "rename_all"
                    | "alias"
                    | "skip"
                    | "skip_serializing"
                    | "skip_deserializing"
                    | "untagged"
                    | "with"
                    | "serialize_with"
                    | "deserialize_with"
            ),
            Self::Field => matches!(
                attr,
                "rename"
                    | "alias"
                    | "skip"
                    | "skip_serializing"
                    | "skip_deserializing"
                    | "skip_serializing_if"
                    | "default"
                    | "flatten"
                    | "with"
                    | "serialize_with"
                    | "deserialize_with"
            ),
        }
    }
}

fn check_attrs(attrs: &mut [Attribute], site: Site, overridden: bool) -> syn::Result<bool> {
    let overridden = overridden || Override::parse(attrs)?.ty.is_some();
    for attr in attrs
        .iter_mut()
        .filter(|attr| attr.path().is_ident("serde"))
    {
        let mut supported = Punctuated::<Meta, Token![,]>::new();
        for meta in attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)? {
            let path = meta.path();
            let name = path
                .get_ident()
                .map(ToString::to_string)
                .unwrap_or_default();
            if site.supports(&name) {
                supported.push(meta);
            } else if !overridden {
                let path_name = path.to_token_stream();
                return Err(syn::Error::new_spanned(
                    path,
                    format!(
                        "Shape cannot model serde attribute `{path_name}`; use #[shape(as = Type)] to describe its wire representation"
                    ),
                ));
            }
        }
        *attr = parse_quote_spanned!(attr.span()=> #[serde(#supported)]);
    }
    Ok(overridden)
}

fn check_input(input: &mut DeriveInput) -> syn::Result<()> {
    let overridden = check_attrs(&mut input.attrs, Site::Container, false)?;
    match &mut input.data {
        syn::Data::Struct(data) => {
            for field in &mut data.fields {
                check_field(field, overridden)?;
            }
        }
        syn::Data::Enum(data) => {
            for variant in &mut data.variants {
                let overridden = check_attrs(&mut variant.attrs, Site::Variant, overridden)?;
                for field in &mut variant.fields {
                    check_field(field, overridden)?;
                }
            }
        }
        syn::Data::Union(_) if !overridden => {
            return Err(syn::Error::new(
                input.ident.span(),
                "Shape requires #[shape(as = Type)] for a union",
            ));
        }
        syn::Data::Union(_) => {}
    }
    Ok(())
}

fn check_field(field: &mut syn::Field, overridden: bool) -> syn::Result<()> {
    if let Some(name) = &field.ident {
        check_reserved(&name.unraw().to_string(), name.span())?;
    }
    check_attrs(&mut field.attrs, Site::Field, overridden)?;
    Ok(())
}

pub(crate) fn expand(mut input: DeriveInput, engine: &TokenStream) -> syn::Result<TokenStream> {
    check_input(&mut input)?;
    let name = &input.ident;
    let rust_name = name.unraw().to_string();
    let source = source(name.span(), engine);
    let registration = linked_type(&input).map(|linked| {
        quote! {
            #engine::shape::__private::submit! {
                #engine::shape::__private::ShapeRegistration {
                    describe: <#linked as #engine::Shape>::describe,
                }
            }
        }
    });

    let component_fields = crate::components::field_macro(&input, engine)?;
    let mut bounds = ShapeBounds::new(&input.generics);
    let registry = Ident::new("__oxblade_registry", Span::mixed_site());
    let direction = Ident::new("__oxblade_direction", Span::mixed_site());
    let mut cx = Context {
        engine,
        registry: &registry,
        direction: &direction,
        serialize: true,
        bounds: &mut bounds,
    };
    let serialize = cx.describe(&input)?;
    cx.serialize = false;
    let deserialize = cx.describe(&input)?;
    let mut generics = input.generics.clone();
    for ty in bounds.types.values() {
        generics
            .make_where_clause()
            .predicates
            .push(parse_quote_spanned!(ty.span()=> #ty: #engine::Shape));
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #engine::Shape for #name #ty_generics #where_clause {
            fn describe(
                #registry: &mut #engine::shape::TypeRegistry,
                #direction: #engine::shape::Direction,
            ) -> #engine::shape::TypeDesc {
                #registry.define::<Self>(#direction, #rust_name, #source, |#registry| {
                    match #direction {
                        #engine::shape::Direction::Serialize => #serialize,
                        #engine::shape::Direction::Deserialize => #deserialize,
                    }
                })
            }
        }
        #registration
        #component_fields
    })
}

struct Context<'a> {
    engine: &'a TokenStream,
    registry: &'a Ident,
    direction: &'a Ident,
    serialize: bool,
    bounds: &'a mut ShapeBounds,
}

impl Context<'_> {
    fn describe(&mut self, input: &DeriveInput) -> syn::Result<TokenStream> {
        let options = Override::parse(&input.attrs)?;
        if let Some(ty) = &options.ty {
            let desc = self.type_desc(ty);
            return Ok(options.displayed(self, desc));
        }
        let serde = Ctxt::new();
        let derive = if self.serialize {
            Derive::Serialize
        } else {
            Derive::Deserialize
        };
        let container = Container::from_ast(&serde, input, derive);
        serde.check()?;
        let container = container.ok_or_else(|| {
            syn::Error::new_spanned(input, "Serde could not read this type's attributes")
        })?;
        let desc = match &container.data {
            Data::Struct(_, fields) if container.attrs.transparent() => {
                let field = fields
                    .iter()
                    .find(|field| field.attrs.transparent())
                    .ok_or_else(|| {
                        syn::Error::new_spanned(
                            input,
                            "a transparent type needs one transparent field",
                        )
                    })?;
                self.field_type(field)?.0
            }
            Data::Struct(style, fields) => {
                let tag = match container.attrs.tag() {
                    TagType::Internal { tag } if self.serialize => Some((
                        tag.as_str(),
                        container.attrs.name().serialize_name(),
                        input.ident.span(),
                    )),
                    _ => None,
                };
                self.payload(*style, fields, container.attrs.default(), tag)?
            }
            Data::Enum(variants) => self.enum_desc(container.attrs.tag(), variants)?,
        };
        Ok(options.displayed(self, desc))
    }

    fn type_desc(&mut self, ty: &Type) -> TokenStream {
        self.bounds.visit_type(ty);
        let Self {
            engine,
            registry,
            direction,
            ..
        } = self;
        quote_spanned!(ty.span()=> <#ty as #engine::Shape>::describe(#registry, #direction))
    }

    fn named<'a>(&self, name: &'a Name, aliases: &'a BTreeSet<String>) -> (&'a str, Vec<&'a str>) {
        if self.serialize {
            (name.serialize_name(), vec![])
        } else {
            let primary = name.deserialize_name();
            (
                primary,
                aliases
                    .iter()
                    .map(String::as_str)
                    .filter(|alias| *alias != primary)
                    .collect(),
            )
        }
    }

    fn enum_desc(&mut self, tag: &TagType, variants: &[Variant<'_>]) -> syn::Result<TokenStream> {
        let engine = self.engine;
        let tagging = match tag {
            TagType::External => quote!(External),
            TagType::Internal { tag } => {
                check_reserved(tag, Span::call_site())?;
                quote!(Internal { tag: #tag })
            }
            TagType::Adjacent { tag, content } => {
                check_reserved(tag, Span::call_site())?;
                check_reserved(content, Span::call_site())?;
                quote!(Adjacent { tag: #tag, content: #content })
            }
            TagType::None => quote!(Untagged),
        };
        let mut descriptions = Vec::new();
        for variant in variants {
            if self.directional(
                variant.attrs.skip_serializing(),
                variant.attrs.skip_deserializing(),
            ) {
                continue;
            }
            let options = Override::parse(&variant.original.attrs)?;
            let (name, aliases) = self.named(variant.attrs.name(), variant.attrs.aliases());
            let location = source(variant.ident.span(), engine);
            let untagged = matches!(tag, TagType::None) || variant.attrs.untagged();
            let custom = self.directional(
                variant.attrs.serialize_with().is_some(),
                variant.attrs.deserialize_with().is_some(),
            );
            let style = match variant.style {
                Style::Newtype if self.field_skipped(&variant.fields[0]) => Style::Unit,
                style => style,
            };
            let payload = if let Some(ty) = &options.ty {
                Some(self.type_desc(ty))
            } else if custom {
                Some(quote!(#engine::shape::TypeDesc::Any))
            } else if matches!(style, Style::Unit) {
                if options.display.is_some() {
                    return Err(syn::Error::new(
                        variant.ident.span(),
                        "a unit variant has no payload for a shape display handler",
                    ));
                }
                None
            } else {
                Some(self.payload(style, &variant.fields, &Default::None, None)?)
            };
            let payload = match payload {
                Some(desc) => {
                    let desc = options.displayed(self, desc);
                    quote!(::core::option::Option::Some(#desc))
                }
                None => quote!(::core::option::Option::None),
            };
            let adjacent_input =
                !self.serialize && !untagged && matches!(tag, TagType::Adjacent { .. });
            let unit_with_custom_payload =
                adjacent_input && matches!(variant.style, Style::Unit) && custom;
            let maybe_optional_newtype =
                adjacent_input && matches!(variant.style, Style::Newtype) && !custom;
            descriptions.push(quote!({
                let payload = #payload;
                let payload_omittable = #unit_with_custom_payload ||
                    (#maybe_optional_newtype && payload.as_ref().is_some_and(#engine::shape::__private::is_option));
                #engine::shape::VariantDesc {
                    name: #name, aliases: vec![#(#aliases),*], untagged: #untagged, payload, payload_omittable, source: #location,
                }
            }));
        }
        Ok(
            quote!(#engine::shape::TypeDesc::Enum(#engine::shape::EnumDesc {
                tag: #engine::shape::EnumTag::#tagging,
                variants: vec![#(#descriptions),*],
            })),
        )
    }

    fn payload(
        &mut self,
        style: Style,
        fields: &[Field<'_>],
        default: &Default,
        tag: Option<(&str, &str, Span)>,
    ) -> syn::Result<TokenStream> {
        let engine = self.engine;
        match style {
            Style::Unit => Ok(quote!(#engine::shape::TypeDesc::Null)),
            Style::Newtype => Ok(self.field_type(&fields[0])?.0),
            Style::Tuple => {
                let mut elements = Vec::new();
                for field in fields {
                    if self.field_skipped(field) {
                        continue;
                    }
                    let (ty, _) = self.field_type(field)?;
                    let omittable = if self.serialize {
                        field.attrs.skip_serializing_if().is_some()
                    } else {
                        !field.attrs.default().is_none() || !default.is_none()
                    };
                    elements.push(
                        quote!(#engine::shape::TupleElement { ty: #ty, omittable: #omittable }),
                    );
                }
                Ok(quote!(#engine::shape::TypeDesc::Tuple(vec![#(#elements),*])))
            }
            Style::Struct => {
                let mut named = Vec::new();
                if let Some((tag, value, span)) = tag {
                    check_reserved(tag, span)?;
                    let location = source(span, engine);
                    named.push(quote!(#engine::shape::FieldDesc {
                        name: #tag, aliases: vec![], presence: #engine::shape::Presence::Required,
                        flatten: false, ty: #engine::shape::TypeDesc::Literal(#value), source: #location,
                    }));
                }
                for field in fields {
                    if !self.field_skipped(field) {
                        named.push(self.named_field(field, default)?);
                    }
                }
                Ok(quote!(#engine::shape::TypeDesc::Struct(vec![#(#named),*])))
            }
        }
    }

    fn named_field(&mut self, field: &Field<'_>, default: &Default) -> syn::Result<TokenStream> {
        let engine = self.engine;
        let (name, aliases) = self.named(field.attrs.name(), field.attrs.aliases());
        check_reserved(name, field.original.span())?;
        for alias in &aliases {
            check_reserved(alias, field.original.span())?;
        }
        let registry = self.registry;
        let direction = self.direction;
        let flatten = field.attrs.flatten();
        let location = source(field.original.span(), engine);
        let (ty, custom) = self.field_type(field)?;
        let (can_omit, option_can_omit) = if self.serialize {
            (field.attrs.skip_serializing_if().is_some(), false)
        } else {
            (
                !field.attrs.default().is_none() || !default.is_none(),
                !custom,
            )
        };
        Ok(quote!({
            let ty = #ty;
            let optional = #engine::shape::__private::is_option(&ty);
            let nullable = #engine::shape::__private::is_nullable(&ty, #registry, #direction);
            let presence = if #can_omit || (#option_can_omit && optional) {
                #engine::shape::Presence::Absent
            } else if nullable {
                #engine::shape::Presence::Nullable
            } else {
                #engine::shape::Presence::Required
            };
            #engine::shape::FieldDesc {
                name: #name, aliases: vec![#(#aliases),*], presence, flatten: #flatten, ty, source: #location,
            }
        }))
    }

    fn field_type(&mut self, field: &Field<'_>) -> syn::Result<(TokenStream, bool)> {
        let options = Override::parse(&field.original.attrs)?;
        let engine = self.engine;
        let custom = self.directional(
            field.attrs.serialize_with().is_some(),
            field.attrs.deserialize_with().is_some(),
        );
        let desc = if let Some(ty) = &options.ty {
            self.type_desc(ty)
        } else if custom {
            quote!(#engine::shape::TypeDesc::Any)
        } else {
            self.type_desc(field.ty)
        };
        Ok((options.displayed(self, desc), custom))
    }

    fn field_skipped(&self, field: &Field<'_>) -> bool {
        self.directional(
            field.attrs.skip_serializing(),
            field.attrs.skip_deserializing(),
        )
    }

    fn directional(&self, serialize: bool, deserialize: bool) -> bool {
        if self.serialize {
            serialize
        } else {
            deserialize
        }
    }
}

fn check_reserved(name: &str, span: Span) -> syn::Result<()> {
    if name == TRUST_KEY {
        return Err(syn::Error::new(
            span,
            "`__oxblade_trust` is reserved for view provenance",
        ));
    }
    Ok(())
}

struct ShapeBounds {
    params: BTreeSet<Ident>,
    types: BTreeMap<String, TypePath>,
}

impl ShapeBounds {
    fn new(generics: &Generics) -> Self {
        Self {
            params: generics
                .type_params()
                .map(|param| param.ident.clone())
                .collect(),
            types: BTreeMap::new(),
        }
    }
}

impl<'ast> Visit<'ast> for ShapeBounds {
    fn visit_type_path(&mut self, ty: &'ast TypePath) {
        let first = &ty.path.segments[0].ident;
        if ty
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "PhantomData")
        {
            return;
        }
        if ty.qself.is_none() && ty.path.leading_colon.is_none() && self.params.contains(first) {
            self.types
                .insert(ty.to_token_stream().to_string(), ty.clone());
        } else if let Some(qself) = &ty.qself {
            let mut receiver = ShapeBounds {
                params: self.params.clone(),
                types: BTreeMap::new(),
            };
            receiver.visit_type(&qself.ty);
            if !receiver.types.is_empty() {
                self.types
                    .insert(ty.to_token_stream().to_string(), ty.clone());
            }
        } else {
            visit::visit_type_path(self, ty);
        }
    }
}
