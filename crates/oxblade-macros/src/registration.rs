use proc_macro2::TokenStream;
use quote::quote_spanned;
use syn::{DeriveInput, LitStr, parse_quote_spanned};

use crate::{linked_type, source};

pub(crate) fn view(input: DeriveInput, engine: &TokenStream) -> syn::Result<TokenStream> {
    let linked = model_type(&input, "View")?;
    let name = &input.ident;
    let mut names = input
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("view"));
    let view_name: LitStr = names
        .next()
        .ok_or_else(|| syn::Error::new(name.span(), "View requires #[view(\"template.name\")]"))?
        .parse_args()?;
    if let Some(extra) = names.next() {
        return Err(syn::Error::new_spanned(
            extra,
            "a view model can only name one template",
        ));
    }
    if view_name.value().trim().is_empty() {
        return Err(syn::Error::new_spanned(
            view_name,
            "view name must be nonempty",
        ));
    }
    let source = source(name.span(), engine);
    let mut generics = input.generics.clone();
    generics
        .make_where_clause()
        .predicates
        .push(parse_quote_spanned!(name.span()=> Self: #engine::Shape));
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote_spanned! {name.span()=>
        impl #impl_generics #engine::View for #name #ty_generics #where_clause {
            const NAME: &'static str = #view_name;
        }

        #engine::shape::__private::submit! {
            #engine::shape::ViewRegistration {
                name: #view_name,
                source: #source,
                describe: <#linked as #engine::Shape>::serialize_shape,
            }
        }
    })
}

pub(crate) fn shared(input: DeriveInput, engine: &TokenStream) -> syn::Result<TokenStream> {
    let linked = model_type(&input, "Shared")?;
    let name = &input.ident;
    let source = source(name.span(), engine);
    let mut generics = input.generics.clone();
    generics
        .make_where_clause()
        .predicates
        .push(parse_quote_spanned!(name.span()=> Self: #engine::Shape));
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote_spanned! {name.span()=>
        impl #impl_generics #engine::Shared for #name #ty_generics #where_clause {}

        #engine::shape::__private::submit! {
            #engine::shape::SharedRegistration {
                type_name: ::core::any::type_name::<#linked>,
                source: #source,
                describe: <#linked as #engine::Shape>::serialize_shape,
            }
        }
    })
}

fn model_type(input: &DeriveInput, derive: &str) -> syn::Result<TokenStream> {
    linked_type(input).ok_or_else(|| {
        syn::Error::new(
            input.ident.span(),
            format!("{derive} registers a concrete model and cannot use type or const parameters"),
        )
    })
}
