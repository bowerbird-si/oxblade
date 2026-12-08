use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use serde_derive_internals::{
    Ctxt, Derive,
    ast::{Container, Data, Field, Style},
};
use syn::{
    DeriveInput, Generics, Ident, Member, TypePath, parse_quote_spanned,
    spanned::Spanned,
    visit::{self, Visit},
};

pub(crate) fn expand(input: DeriveInput, engine: &TokenStream) -> syn::Result<TokenStream> {
    let ctxt = Ctxt::new();
    let container = Container::from_ast(&ctxt, &input, Derive::Serialize);
    let container = match (container, ctxt.check()) {
        (Some(container), Ok(())) => container,
        (_, Err(error)) => return Err(error),
        (None, Ok(())) => {
            return Err(syn::Error::new(
                input.ident.span(),
                "TemplateData could not inspect this type",
            ));
        }
    };

    if container.attrs.remote().is_some() {
        return Err(syn::Error::new(
            input.ident.span(),
            "TemplateData does not support #[serde(remote)]",
        ));
    }

    let Data::Struct(style, fields) = &container.data else {
        return Err(syn::Error::new(
            input.ident.span(),
            "TemplateData supports named structs and #[serde(transparent)] newtype structs; use render_json for enums",
        ));
    };

    if container.attrs.transparent() {
        return expand_transparent(&input, fields, engine);
    }

    if !matches!(style, Style::Struct) {
        return Err(syn::Error::new(
            input.ident.span(),
            "TemplateData supports named structs and #[serde(transparent)] newtype structs",
        ));
    }

    expand_named_struct(&input, fields, engine)
}

fn expand_transparent(
    input: &DeriveInput,
    fields: &[Field<'_>],
    engine: &TokenStream,
) -> syn::Result<TokenStream> {
    let mut visible = fields
        .iter()
        .filter(|field| !field.attrs.skip_serializing());
    let Some(field) = visible.next() else {
        return Err(syn::Error::new(
            input.ident.span(),
            "transparent TemplateData struct requires one non-skipped field",
        ));
    };
    if visible.next().is_some() {
        return Err(syn::Error::new(
            input.ident.span(),
            "transparent TemplateData struct may only have one non-skipped field",
        ));
    }
    if field.attrs.serialize_with().is_some() {
        return Err(syn::Error::new_spanned(
            field.original,
            "TemplateData does not support #[serde(serialize_with)] or #[serde(with)]",
        ));
    }

    let name = &input.ident;
    let member = &field.member;
    let mut generics = input.generics.clone();
    add_bounds(&mut generics, std::slice::from_ref(&field), engine);
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    Ok(quote_spanned! {name.span()=>
        impl #impl_generics #engine::TemplateData for #name #ty_generics #where_clause {
            #[inline]
            fn to_template_value(&self) -> #engine::value::Value<'_> {
                #engine::TemplateData::to_template_value(&self.#member)
            }

            #[inline]
            fn write_root_fields<'__oxblade_a>(
                &'__oxblade_a self,
                out: &mut #engine::value::ValueMap<'__oxblade_a>,
            ) -> bool {
                #engine::TemplateData::write_root_fields(&self.#member, out)
            }

            #[inline]
            fn template_field(&self, name: &str) -> ::core::option::Option<#engine::value::Value<'_>> {
                #engine::TemplateData::template_field(&self.#member, name)
            }

            #[inline]
            fn template_len(&self) -> ::core::option::Option<usize> {
                #engine::TemplateData::template_len(&self.#member)
            }
        }
    })
}

fn expand_named_struct(
    input: &DeriveInput,
    fields: &[Field<'_>],
    engine: &TokenStream,
) -> syn::Result<TokenStream> {
    let mut visible = Vec::new();
    for field in fields {
        if field.attrs.skip_serializing() {
            continue;
        }
        if field.attrs.serialize_with().is_some() {
            return Err(syn::Error::new_spanned(
                field.original,
                "TemplateData does not support #[serde(serialize_with)] or #[serde(with)]",
            ));
        }
        visible.push(field);
    }

    let name = &input.ident;
    let mut generics = input.generics.clone();
    add_bounds(&mut generics, &visible, engine);
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    let mut has_dynamic_count = false;
    let mut direct_match_arms = Vec::new();
    let mut flattened_field_checks = Vec::new();
    let mut root_writes = Vec::new();
    let mut entry_pushes = Vec::new();
    let mut name_pushes = Vec::new();
    let mut len_exprs = Vec::new();

    for field in &visible {
        let member: &Member = &field.member;
        let skip_if = field.attrs.skip_serializing_if();
        let is_flattened = field.attrs.flatten();
        if skip_if.is_some() || is_flattened {
            has_dynamic_count = true;
        }

        if is_flattened {
            if let Some(pred) = skip_if {
                flattened_field_checks.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        if let ::core::option::Option::Some(value) = #engine::TemplateData::template_field(&self.#member, name) {
                            return ::core::option::Option::Some(value);
                        }
                    }
                });
                root_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        let _ = #engine::TemplateData::write_root_fields(&self.#member, out);
                    }
                });
                entry_pushes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        #engine::native::__private::push_flattened_entries(&self.#member, &mut out, limit)?;
                    }
                });
                name_pushes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        #engine::native::__private::push_flattened_field_names(&self.#member, &mut names);
                    }
                });
                len_exprs.push(quote_spanned! {field.original.span()=>
                    if #pred(&self.#member) {
                        0usize
                    } else {
                        #engine::native::__private::flattened_len(&self.#member)
                    }
                });
            } else {
                flattened_field_checks.push(quote_spanned! {field.original.span()=>
                    if let ::core::option::Option::Some(value) = #engine::TemplateData::template_field(&self.#member, name) {
                        return ::core::option::Option::Some(value);
                    }
                });
                root_writes.push(quote_spanned! {field.original.span()=>
                    let _ = #engine::TemplateData::write_root_fields(&self.#member, out);
                });
                entry_pushes.push(quote_spanned! {field.original.span()=>
                    #engine::native::__private::push_flattened_entries(&self.#member, &mut out, limit)?;
                });
                name_pushes.push(quote_spanned! {field.original.span()=>
                    #engine::native::__private::push_flattened_field_names(&self.#member, &mut names);
                });
                len_exprs.push(quote_spanned! {field.original.span()=>
                    #engine::native::__private::flattened_len(&self.#member)
                });
            }
        } else {
            let wire_name = field.attrs.name().serialize_name();
            if let Some(pred) = skip_if {
                direct_match_arms.push(quote_spanned! {field.original.span()=>
                    #wire_name if !#pred(&self.#member) => {
                        return ::core::option::Option::Some(
                            #engine::TemplateData::to_template_value(&self.#member)
                        );
                    }
                });
                root_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        out.insert(
                            ::std::string::String::from(#wire_name),
                            #engine::TemplateData::to_template_value(&self.#member),
                        );
                    }
                });
                entry_pushes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        if out.len() >= limit {
                            return ::core::result::Result::Err(#engine::native::__private::expansion_error());
                        }
                        out.push((
                            #engine::value::Value::Str(::std::borrow::Cow::Borrowed(#wire_name)),
                            #engine::TemplateData::to_template_value(&self.#member),
                        ));
                    }
                });
                name_pushes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        names.push(::std::borrow::Cow::Borrowed(#wire_name));
                    }
                });
                len_exprs.push(quote_spanned! {field.original.span()=>
                    usize::from(!#pred(&self.#member))
                });
            } else {
                direct_match_arms.push(quote_spanned! {field.original.span()=>
                    #wire_name => {
                        return ::core::option::Option::Some(
                            #engine::TemplateData::to_template_value(&self.#member)
                        );
                    }
                });
                root_writes.push(quote_spanned! {field.original.span()=>
                    out.insert(
                        ::std::string::String::from(#wire_name),
                        #engine::TemplateData::to_template_value(&self.#member),
                    );
                });
                entry_pushes.push(quote_spanned! {field.original.span()=>
                    if out.len() >= limit {
                        return ::core::result::Result::Err(#engine::native::__private::expansion_error());
                    }
                    out.push((
                        #engine::value::Value::Str(::std::borrow::Cow::Borrowed(#wire_name)),
                        #engine::TemplateData::to_template_value(&self.#member),
                    ));
                });
                name_pushes.push(quote_spanned! {field.original.span()=>
                    names.push(::std::borrow::Cow::Borrowed(#wire_name));
                });
                len_exprs.push(quote!(1usize));
            }
        }
    }

    let static_count = visible.len();
    let count_expr = if !has_dynamic_count {
        quote!(#static_count)
    } else if len_exprs.is_empty() {
        quote!(0usize)
    } else {
        quote!(0usize #(+ #len_exprs)*)
    };

    let reserve_root = if !has_dynamic_count && static_count > 0 {
        quote!(out.reserve(#static_count);)
    } else {
        quote!()
    };

    let entries_body = if !has_dynamic_count {
        let mut pairs = Vec::with_capacity(visible.len());
        for field in &visible {
            let member = &field.member;
            let wire_name = field.attrs.name().serialize_name();
            pairs.push(quote_spanned! {field.original.span()=>
                (
                    #engine::value::Value::Str(::std::borrow::Cow::Borrowed(#wire_name)),
                    #engine::TemplateData::to_template_value(&self.#member),
                )
            });
        }
        quote! {
            if #static_count > limit {
                return ::core::result::Result::Err(#engine::native::__private::expansion_error());
            }
            ::core::result::Result::Ok(vec![#(#pairs),*])
        }
    } else {
        quote! {
            let mut out = ::std::vec::Vec::new();
            #(#entry_pushes)*
            ::core::result::Result::Ok(out)
        }
    };

    let field_lookup_body = if direct_match_arms.is_empty() {
        quote! {
            let _ = name;
            #(#flattened_field_checks)*
            ::core::option::Option::None
        }
    } else {
        quote! {
            match name {
                #(#direct_match_arms)*
                _ => {}
            }
            #(#flattened_field_checks)*
            ::core::option::Option::None
        }
    };

    let field_names_body = if name_pushes.is_empty() {
        quote!(::std::vec::Vec::new())
    } else {
        quote! {
            let mut names = ::std::vec::Vec::with_capacity(#static_count);
            #(#name_pushes)*
            names
        }
    };

    Ok(quote_spanned! {name.span()=>
        impl #impl_generics #engine::TemplateData for #name #ty_generics #where_clause {
            #[inline]
            fn to_template_value(&self) -> #engine::value::Value<'_> {
                #engine::native::__private::struct_value(self)
            }

            fn write_root_fields<'__oxblade_a>(
                &'__oxblade_a self,
                out: &mut #engine::value::ValueMap<'__oxblade_a>,
            ) -> bool {
                let _ = out;
                #reserve_root
                #(#root_writes)*
                true
            }

            #[inline]
            fn template_field(&self, name: &str) -> ::core::option::Option<#engine::value::Value<'_>> {
                #field_lookup_body
            }

            #[inline]
            fn template_len(&self) -> ::core::option::Option<usize> {
                ::core::option::Option::Some(#count_expr)
            }
        }

        impl #impl_generics #engine::native::__private::NativeStruct for #name #ty_generics #where_clause {
            #[inline]
            fn native_len(&self) -> usize {
                #count_expr
            }

            fn native_field_names(&self) -> ::std::vec::Vec<::std::borrow::Cow<'_, str>> {
                #field_names_body
            }

            fn native_entries<'__oxblade_a>(
                &'__oxblade_a self,
                limit: usize,
            ) -> #engine::error::Result<::std::vec::Vec<(#engine::value::Value<'__oxblade_a>, #engine::value::Value<'__oxblade_a>)>> {
                #entries_body
            }

            fn native_method<'__oxblade_a>(
                &self,
                name: &str,
                args: ::std::vec::Vec<#engine::value::Arg<'__oxblade_a, '_>>,
                limits: #engine::library::CallLimits<'_>,
            ) -> ::core::option::Option<#engine::error::Result<#engine::value::Value<'__oxblade_a>>> {
                #[allow(unused_imports)]
                use #engine::native::__private::{
                    InvokeNativeMethod as _, InvokeNativeMethodFallback as _,
                };
                (&&#engine::native::__private::MethodProbe(self)).invoke_native(name, args, limits)
            }
        }
    })
}

fn add_bounds(generics: &mut Generics, fields: &[&Field<'_>], engine: &TokenStream) {
    let mut bounds = NativeBounds::new(generics);
    for field in fields {
        bounds.visit_type(field.ty);
    }
    let where_clause = generics.make_where_clause();
    for ty in bounds.types.into_values() {
        where_clause
            .predicates
            .push(parse_quote_spanned!(ty.span()=> #ty: #engine::TemplateData));
    }
}

struct NativeBounds {
    params: BTreeSet<Ident>,
    types: BTreeMap<String, TypePath>,
}

impl NativeBounds {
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

impl<'ast> Visit<'ast> for NativeBounds {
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
            let mut receiver = NativeBounds {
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
