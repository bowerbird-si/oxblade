use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use serde_derive_internals::{
    Ctxt, Derive,
    ast::{Container, Data, Field, Style},
    attr::TagType,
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
    if container.attrs.type_into().is_some() {
        return Err(syn::Error::new(
            input.ident.span(),
            "TemplateData does not support #[serde(into)]; use render_json instead",
        ));
    }
    if !matches!(container.attrs.tag(), TagType::External) {
        return Err(syn::Error::new(
            input.ident.span(),
            "TemplateData does not support #[serde(tag)], #[serde(content)], or #[serde(untagged)] on structs; use render_json instead",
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
    let Some(field) = fields.iter().find(|field| field.attrs.transparent()) else {
        return Err(syn::Error::new(
            input.ident.span(),
            "transparent TemplateData struct requires one non-zero-sized field",
        ));
    };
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
            fn write_root_fields_bounded<'__oxblade_a>(
                &'__oxblade_a self,
                out: &mut #engine::value::ValueMap<'__oxblade_a>,
                limit: usize,
            ) -> #engine::error::Result<bool> {
                #engine::TemplateData::write_root_fields_bounded(&self.#member, out, limit)
            }

            #[inline]
            fn write_root_keys<'__oxblade_a>(
                &'__oxblade_a self,
                out: &mut #engine::native::__private::IndexSet<::std::borrow::Cow<'__oxblade_a, str>>,
            ) -> bool {
                #engine::TemplateData::write_root_keys(&self.#member, out)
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
    let mut seen_direct_names = BTreeSet::new();
    let mut has_flatten = false;
    let mut has_skip_if = false;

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
        if field.attrs.flatten() {
            has_flatten = true;
        } else {
            let wire_name = field.attrs.name().serialize_name();
            if !seen_direct_names.insert(wire_name) {
                return Err(syn::Error::new_spanned(
                    field.original,
                    format!("duplicate serialized field name `{wire_name}`"),
                ));
            }
        }
        if field.attrs.skip_serializing_if().is_some() {
            has_skip_if = true;
        }
        visible.push(field);
    }

    let name = &input.ident;
    let mut generics = input.generics.clone();
    add_bounds(&mut generics, &visible, engine);
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    let mut root_writes = Vec::new();
    let mut bounded_root_writes = Vec::new();
    let mut key_writes = Vec::new();

    for field in &visible {
        let member: &Member = &field.member;
        let skip_if = field.attrs.skip_serializing_if();
        if field.attrs.flatten() {
            if let Some(pred) = skip_if {
                root_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        let _ = #engine::TemplateData::write_root_fields(&self.#member, out);
                    }
                });
                bounded_root_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        #engine::native::__private::push_flattened_bounded(&self.#member, out, limit)?;
                    }
                });
                key_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        let _ = #engine::TemplateData::write_root_keys(&self.#member, out);
                    }
                });
            } else {
                root_writes.push(quote_spanned! {field.original.span()=>
                    let _ = #engine::TemplateData::write_root_fields(&self.#member, out);
                });
                bounded_root_writes.push(quote_spanned! {field.original.span()=>
                    #engine::native::__private::push_flattened_bounded(&self.#member, out, limit)?;
                });
                key_writes.push(quote_spanned! {field.original.span()=>
                    let _ = #engine::TemplateData::write_root_keys(&self.#member, out);
                });
            }
        } else {
            let wire_name = field.attrs.name().serialize_name();
            if let Some(pred) = skip_if {
                root_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        out.insert(
                            ::std::string::String::from(#wire_name),
                            #engine::TemplateData::to_template_value(&self.#member),
                        );
                    }
                });
                bounded_root_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        #engine::native::__private::insert_direct_bounded(
                            out,
                            #wire_name,
                            #engine::TemplateData::to_template_value(&self.#member),
                            limit,
                        )?;
                    }
                });
                key_writes.push(quote_spanned! {field.original.span()=>
                    if !#pred(&self.#member) {
                        out.insert(::std::borrow::Cow::Borrowed(#wire_name));
                    }
                });
            } else {
                root_writes.push(quote_spanned! {field.original.span()=>
                    out.insert(
                        ::std::string::String::from(#wire_name),
                        #engine::TemplateData::to_template_value(&self.#member),
                    );
                });
                bounded_root_writes.push(quote_spanned! {field.original.span()=>
                    #engine::native::__private::insert_direct_bounded(
                        out,
                        #wire_name,
                        #engine::TemplateData::to_template_value(&self.#member),
                        limit,
                    )?;
                });
                key_writes.push(quote_spanned! {field.original.span()=>
                    out.insert(::std::borrow::Cow::Borrowed(#wire_name));
                });
            }
        }
    }

    let static_count = visible.len();
    let reserve_root = if !has_flatten && !has_skip_if && static_count > 0 {
        quote!(out.reserve(#static_count);)
    } else {
        quote!()
    };

    let (field_lookup_body, count_expr, field_names_body, entries_body) = if has_flatten {
        // Check fields in reverse declaration order so duplicate keys match `write_root_fields`
        // and `serde_json::to_value` (last-wins).
        let mut reverse_checks = Vec::new();
        for field in visible.iter().rev() {
            let member = &field.member;
            let skip_if = field.attrs.skip_serializing_if();
            if field.attrs.flatten() {
                if let Some(pred) = skip_if {
                    reverse_checks.push(quote_spanned! {field.original.span()=>
                        if !#pred(&self.#member) {
                            if let ::core::option::Option::Some(value) = #engine::TemplateData::template_field(&self.#member, name) {
                                return ::core::option::Option::Some(value);
                            }
                        }
                    });
                } else {
                    reverse_checks.push(quote_spanned! {field.original.span()=>
                        if let ::core::option::Option::Some(value) = #engine::TemplateData::template_field(&self.#member, name) {
                            return ::core::option::Option::Some(value);
                        }
                    });
                }
            } else {
                let wire_name = field.attrs.name().serialize_name();
                if let Some(pred) = skip_if {
                    reverse_checks.push(quote_spanned! {field.original.span()=>
                        if name == #wire_name && !#pred(&self.#member) {
                            return ::core::option::Option::Some(
                                #engine::TemplateData::to_template_value(&self.#member)
                            );
                        }
                    });
                } else {
                    reverse_checks.push(quote_spanned! {field.original.span()=>
                        if name == #wire_name {
                            return ::core::option::Option::Some(
                                #engine::TemplateData::to_template_value(&self.#member)
                            );
                        }
                    });
                }
            }
        }
        (
            quote! {
                #(#reverse_checks)*
                ::core::option::Option::None
            },
            quote!(#engine::native::__private::flattened_struct_len(self)),
            quote!(#engine::native::__private::flattened_struct_names(self)),
            quote!(#engine::native::__private::flattened_struct_entries(self, limit)),
        )
    } else {
        let mut direct_match_arms = Vec::new();
        let mut entry_pushes = Vec::new();
        let mut name_pushes = Vec::new();
        let mut len_exprs = Vec::new();

        for field in &visible {
            let member = &field.member;
            let wire_name = field.attrs.name().serialize_name();
            if let Some(pred) = field.attrs.skip_serializing_if() {
                direct_match_arms.push(quote_spanned! {field.original.span()=>
                    #wire_name if !#pred(&self.#member) => {
                        return ::core::option::Option::Some(
                            #engine::TemplateData::to_template_value(&self.#member)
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
                    ::core::primitive::usize::from(!#pred(&self.#member))
                });
            } else {
                direct_match_arms.push(quote_spanned! {field.original.span()=>
                    #wire_name => {
                        return ::core::option::Option::Some(
                            #engine::TemplateData::to_template_value(&self.#member)
                        );
                    }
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

        let field_lookup = if direct_match_arms.is_empty() {
            quote! {
                let _ = name;
                ::core::option::Option::None
            }
        } else {
            quote! {
                match name {
                    #(#direct_match_arms)*
                    _ => ::core::option::Option::None,
                }
            }
        };

        let count_expr = if !has_skip_if {
            quote!(#static_count)
        } else if len_exprs.is_empty() {
            quote!(0usize)
        } else {
            quote!(0usize #(+ #len_exprs)*)
        };

        let field_names = if name_pushes.is_empty() {
            quote!(::std::vec::Vec::new())
        } else {
            quote! {
                let mut names = ::std::vec::Vec::with_capacity(#static_count);
                #(#name_pushes)*
                names
            }
        };

        let entries = if !has_skip_if {
            if visible.is_empty() {
                quote! {
                    let _ = limit;
                    ::core::result::Result::Ok(::std::vec::Vec::new())
                }
            } else {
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
                    ::core::result::Result::Ok(::std::vec![#(#pairs),*])
                }
            }
        } else {
            quote! {
                let mut out = ::std::vec::Vec::new();
                #(#entry_pushes)*
                ::core::result::Result::Ok(out)
            }
        };

        (field_lookup, count_expr, field_names, entries)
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
                let _ = &*out;
                #reserve_root
                #(#root_writes)*
                true
            }

            fn write_root_fields_bounded<'__oxblade_a>(
                &'__oxblade_a self,
                out: &mut #engine::value::ValueMap<'__oxblade_a>,
                limit: usize,
            ) -> #engine::error::Result<bool> {
                let _ = (&*out, limit);
                #(#bounded_root_writes)*
                ::core::result::Result::Ok(true)
            }

            fn write_root_keys<'__oxblade_a>(
                &'__oxblade_a self,
                out: &mut #engine::native::__private::IndexSet<::std::borrow::Cow<'__oxblade_a, str>>,
            ) -> bool {
                let _ = &*out;
                #(#key_writes)*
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
