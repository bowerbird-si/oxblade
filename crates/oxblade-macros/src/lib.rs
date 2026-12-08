//! Derives for oxblade's template types and model registrations.

mod components;
mod derive_native;
mod derive_shape;
mod registration;

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::{DeriveInput, Ident, parse_macro_input};

/// Describes a type's Serde representation for Blade.
#[proc_macro_derive(Shape, attributes(serde, shape, inject))]
pub fn derive_shape(input: TokenStream) -> TokenStream {
    expand(
        parse_macro_input!(input as DeriveInput),
        derive_shape::expand,
    )
}

/// Derives zero-copy native data access for rendering structs without `serde_json` materialization.
#[proc_macro_derive(TemplateData, attributes(serde))]
pub fn derive_template_data(input: TokenStream) -> TokenStream {
    expand(
        parse_macro_input!(input as DeriveInput),
        derive_native::expand,
    )
}

/// Associates a serializable model with the template named by `#[view("name")]`.
#[proc_macro_derive(View, attributes(view, serde, shape))]
pub fn derive_view(input: TokenStream) -> TokenStream {
    expand(parse_macro_input!(input as DeriveInput), registration::view)
}

/// Registers a serializable model that supplies shared data for Blade views.
#[proc_macro_derive(Shared, attributes(serde, shape))]
pub fn derive_shared(input: TokenStream) -> TokenStream {
    expand(
        parse_macro_input!(input as DeriveInput),
        registration::shared,
    )
}

/// Registers a class component and its lifecycle and exposed methods.
///
/// Field, view-data and method-result projections use bounded serialization.
/// A component instance and any owned hook result must be safe to drop after
/// success or error. Custom callback and serialization code must use bounded stack space.
#[proc_macro_attribute]
pub fn component(args: TokenStream, input: TokenStream) -> TokenStream {
    let options = parse_macro_input!(args as components::Options);
    let item = parse_macro_input!(input as syn::Item);
    attribute_result(components::component(
        options,
        item,
        &engine_path(Span::call_site()),
    ))
}

/// Registers the public and explicitly exposed methods of a receiver type.
///
/// Use `#[oxblade::methods(native)]` (or an impl with lifetime parameters such as
/// `impl<'a> Post<'a>`) for native or borrowed receivers that do not implement `Deserialize`.
///
/// Owned return values must be safe to drop even when bounded serialization
/// rejects them. Custom method and serialization code must use bounded stack space.
#[proc_macro_attribute]
pub fn methods(args: TokenStream, input: TokenStream) -> TokenStream {
    let options = parse_macro_input!(args as components::MethodsOptions);
    let item = parse_macro_input!(input as syn::ItemImpl);
    attribute_result(components::methods(
        options,
        item,
        &engine_path(Span::call_site()),
    ))
}

/// Marks a method for exposure within a component or receiver implementation.
#[proc_macro_attribute]
pub fn expose(_args: TokenStream, input: TokenStream) -> TokenStream {
    let method = parse_macro_input!(input as syn::ImplItemFn);
    syn::Error::new_spanned(
        method,
        "#[expose] belongs inside #[oxblade::component] or #[oxblade::methods]",
    )
    .into_compile_error()
    .into()
}

fn attribute_result(result: syn::Result<TokenStream2>) -> TokenStream {
    result.unwrap_or_else(syn::Error::into_compile_error).into()
}

fn engine_path(span: Span) -> TokenStream2 {
    match crate_name("oxblade") {
        Ok(FoundCrate::Name(name)) => {
            let name = Ident::new(&name, span);
            quote!(::#name)
        }
        _ => quote!(::oxblade),
    }
}

fn expand(
    input: DeriveInput,
    derive: impl FnOnce(DeriveInput, &TokenStream2) -> syn::Result<TokenStream2>,
) -> TokenStream {
    let path = match crate_name("oxblade") {
        Ok(FoundCrate::Name(name)) => {
            let name = Ident::new(&name, Span::call_site());
            quote!(::#name)
        }
        Ok(FoundCrate::Itself) => quote!(::oxblade),
        Err(error) => {
            return syn::Error::new(input.ident.span(), error)
                .into_compile_error()
                .into();
        }
    };
    derive(input, &path)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn source(span: Span, engine: &TokenStream2) -> TokenStream2 {
    quote_spanned!(span=> #engine::shape::__private::source(file!(), line!(), column!()))
}

fn linked_type(input: &DeriveInput) -> Option<TokenStream2> {
    let name = &input.ident;
    let lifetimes: Vec<_> = input
        .generics
        .lifetimes()
        .map(|_| quote!('static))
        .collect();
    if input.generics.type_params().next().is_some()
        || input.generics.const_params().next().is_some()
    {
        None
    } else if lifetimes.is_empty() {
        Some(quote!(#name))
    } else {
        Some(quote!(#name<#(#lifetimes),*>))
    }
}
