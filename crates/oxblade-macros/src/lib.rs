//! Derives for oxblade's template types and model registrations.

mod derive_shape;
mod registration;

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::{DeriveInput, Ident, parse_macro_input};

/// Describes a type's Serde representation for Blade.
#[proc_macro_derive(Shape, attributes(serde, shape))]
pub fn derive_shape(input: TokenStream) -> TokenStream {
    expand(
        parse_macro_input!(input as DeriveInput),
        derive_shape::expand,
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
