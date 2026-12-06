use proc_macro2::TokenStream;
use quote::{ToTokens, format_ident, quote};
use serde_derive_internals::{
    Ctxt, Derive,
    ast::{Container, Data, Style},
};
use syn::{
    Attribute, DeriveInput, FnArg, Ident, ImplItem, ImplItemFn, Item, ItemImpl, LitStr, ReturnType,
    Token, Type, Visibility, bracketed,
    ext::IdentExt,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

#[derive(Default)]
pub(crate) struct Options {
    name: Option<LitStr>,
    except: Vec<String>,
}

impl Parse for Options {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut options = Self::default();
        if input.peek(LitStr) {
            options.name = Some(input.parse()?);
            if input.is_empty() {
                return Ok(options);
            }
            input.parse::<Token![,]>()?;
        }
        if !input.is_empty() {
            let key: Ident = input.parse()?;
            if key != "except" {
                return Err(syn::Error::new(key.span(), "expected except = [...]"));
            }
            input.parse::<Token![=]>()?;
            let fields;
            bracketed!(fields in input);
            options.except = Punctuated::<syn::Expr, Token![,]>::parse_terminated(&fields)?
                .into_iter()
                .map(|field| match field {
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(name),
                        ..
                    }) => Ok(name.value()),
                    syn::Expr::Path(path) if path.path.get_ident().is_some() => Ok(path
                        .path
                        .get_ident()
                        .map(Ident::to_string)
                        .unwrap_or_default()),
                    other => Err(syn::Error::new_spanned(other, "expected a member name")),
                })
                .collect::<syn::Result<_>>()?;
        }
        Ok(options)
    }
}

pub(crate) fn component(
    options: Options,
    item: Item,
    engine: &TokenStream,
) -> syn::Result<TokenStream> {
    match item {
        Item::Impl(item) => implementation(options, item, engine),
        Item::Struct(mut item) => {
            if !item.generics.params.is_empty() || !matches!(item.fields, syn::Fields::Named(_)) {
                return Err(syn::Error::new_spanned(
                    item,
                    "component requires a concrete named struct",
                ));
            }
            let name = &item.ident;
            let fields = field_macro(&syn::parse2(quote!(#item))?, engine)?;
            for field in &mut item.fields {
                if take_marker(&mut field.attrs, "inject") && !has_serde_skip(&field.attrs) {
                    field.attrs.push(syn::parse_quote!(#[serde(skip)]));
                }
            }
            let item_impl = syn::parse_quote!(impl #name {});
            let implementation = implementation(options, item_impl, engine)?;
            // Shape derives the field projection for the common impl spelling. The struct spelling
            // supplies it here so it can retain injection metadata after removing #[inject].
            Ok(quote!(#item #fields #implementation))
        }
        other => Err(syn::Error::new_spanned(
            other,
            "component requires a named struct or inherent impl",
        )),
    }
}

fn has_serde_skip(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("serde"))
        .any(|attr| {
            attr.parse_args_with(Punctuated::<syn::Meta, Token![,]>::parse_terminated)
                .is_ok_and(|flags| flags.iter().any(|flag| flag.path().is_ident("skip")))
        })
}

pub(crate) fn field_macro(input: &DeriveInput, engine: &TokenStream) -> syn::Result<TokenStream> {
    if !input.generics.params.is_empty() {
        return Ok(TokenStream::new());
    }
    let cx = Ctxt::new();
    let container = Container::from_ast(&cx, input, Derive::Serialize);
    cx.check()?;
    let Some(container) = container else {
        return Ok(TokenStream::new());
    };
    let Data::Struct(Style::Struct, fields) = container.data else {
        return Ok(TokenStream::new());
    };

    let mut inject = Vec::new();
    let mut expose = Vec::new();
    let mut projected = Vec::new();
    for field in &fields {
        let syn::Member::Named(ident) = &field.member else {
            continue;
        };
        let name = ident.unraw().to_string();
        let rename = field.attrs.name().serialize_name();
        if field
            .original
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("inject"))
        {
            inject.push(quote!($instance.#ident = $services.get()?;));
        } else if !field.attrs.skip_serializing() {
            projected.push(quote!((#name, #rename)));
            expose.push(quote! {
                if !$except.contains(&#name) && !$except.contains(&#rename) {
                    output.insert(#name.into(), #engine::render::components::serialize_value(&$instance.#ident)?);
                }
            });
        }
    }
    let projection = field_macro_name(&input.ident);
    let mutability = (!expose.is_empty()).then(|| quote!(mut));
    Ok(quote! {
        #[allow(unused_macros)]
        macro_rules! #projection {
            (inject $instance:ident, $services:ident) => {{ #(#inject)* Ok(()) }};
            (projected) => { &[#(#projected),*] };
            (fields $instance:ident, $except:ident) => {{
                let #mutability output = #engine::value::ValueMap::new();
                #(#expose)*
                Ok(output)
            }};
        }
    })
}

fn field_macro_name(name: &Ident) -> Ident {
    format_ident!("__oxblade_fields_{}", name.unraw())
}

fn type_name(ty: &Type) -> syn::Result<&Ident> {
    if let Type::Path(path) = ty
        && let Some(name) = path.path.segments.last()
    {
        return Ok(&name.ident);
    }
    Err(syn::Error::new_spanned(
        ty,
        "expected a named receiver type",
    ))
}

fn concrete_impl(item: &ItemImpl) -> syn::Result<&Ident> {
    if !item.generics.params.is_empty() || item.trait_.is_some() {
        return Err(syn::Error::new_spanned(
            item,
            "expected a concrete inherent impl",
        ));
    }
    type_name(&item.self_ty)
}

fn implementation(
    options: Options,
    mut item: ItemImpl,
    engine: &TokenStream,
) -> syn::Result<TokenStream> {
    let name = concrete_impl(&item)?.clone();
    let ty = item.self_ty.clone();
    let name = options
        .name
        .map(|name| name.value())
        .unwrap_or_else(|| kebab(&name.unraw().to_string()));
    if name.is_empty() {
        return Err(syn::Error::new_spanned(
            &ty,
            "component name cannot be empty",
        ));
    }
    let except = options.except;
    let default_view = name
        .split_once("::")
        .map_or_else(|| format!("components.{name}"), |_| name.clone());
    let runtime = quote!(#engine::render::components);
    let mut hooks = Vec::new();
    let mut method_names = Vec::new();
    let mut checked_methods = Vec::new();
    let mut extra_view_data = false;
    let mut arms = Vec::new();
    let mut render = None;
    for member in &mut item.items {
        let ImplItem::Fn(method) = member else {
            continue;
        };
        let exposed = take_marker(&mut method.attrs, "expose");
        let label = method.sig.ident.unraw().to_string();
        match label.as_str() {
            "should_render" => hooks.push(quote!(
                fn enabled(&self) -> bool {
                    self.should_render()
                }
            )),
            "with_attributes" => {
                let arg = method.sig.inputs.iter().nth(1);
                let owned = matches!(arg, Some(FnArg::Typed(argument)) if !matches!(&*argument.ty, Type::Reference(_)));
                let args = if owned {
                    quote!(attributes.clone())
                } else {
                    quote!(attributes)
                };
                let call = call_result(method, quote!(<#ty>::with_attributes(self, #args)));
                let is_bag = match &method.sig.output {
                    ReturnType::Type(_, ty) => {
                        type_name(ty).is_ok_and(|name| name == "AttributeBag")
                            || (type_name(ty).is_ok_and(|name| name == "Result")
                                && ty.to_token_stream().to_string().contains("AttributeBag"))
                    }
                    ReturnType::Default => false,
                };
                let body = if is_bag {
                    quote!(*attributes = #call;)
                } else {
                    quote!(#call;)
                };
                hooks.push(quote! {
                    fn with_attributes(&mut self, attributes: &mut #engine::attributes::AttributeBag)
                        -> #engine::error::Result<()> {
                        #body
                        Ok(())
                    }
                });
            }
            "view" => {
                extra_view_data = true;
                let args = view_args(method)?;
                let call = call_result(method, quote!(self.view(#(#args),*)));
                hooks.push(quote! {
                    fn view_data<'a>(&self, cx: &#runtime::ComponentContext<'_, '_>)
                        -> #engine::error::Result<#engine::value::ValueMap<'a>> {
                        #runtime::serialize_fields(#call)
                    }
                });
            }
            "template" => {
                if render.is_some() {
                    return Err(syn::Error::new_spanned(
                        method,
                        "choose either template or render",
                    ));
                }
                render = Some(quote!(Ok(#runtime::ComponentRender::Template(Self::template()))));
            }
            "render" => {
                if render.is_some() {
                    return Err(syn::Error::new_spanned(
                        method,
                        "choose either template or render",
                    ));
                }
                render = Some(render_hook(method, &runtime)?);
            }
            _ if exposed && !except.contains(&label) => {
                let arity = method.sig.inputs.len().saturating_sub(1);
                checked_methods.push(quote!((#label, #arity)));
                method_names.push(label);
                arms.push(method_arm(method, &runtime, engine)?);
            }
            _ => {}
        }
    }
    let checked_view = if render.is_none() {
        quote!(::core::option::Option::Some(#default_view))
    } else {
        quote!(::core::option::Option::None)
    };
    let render =
        render.unwrap_or_else(|| quote!(Ok(#runtime::ComponentRender::View(#default_view.into()))));
    let projection = field_macro_name(type_name(&ty)?);

    Ok(quote! {
        #item

        impl #runtime::ClassComponent for #ty {
            #(#hooks)*

            fn inject(&mut self, services: &#runtime::ComponentServices) -> #engine::error::Result<()> {
                #projection!(inject self, services)
            }

            fn fields<'a>(&self) -> #engine::error::Result<#engine::value::ValueMap<'a>> {
                let except: &[&str] = &[#(#except),*];
                #projection!(fields self, except)
            }

            fn methods() -> &'static [&'static str] { &[#(#method_names),*] }

            fn call<'a>(&self, name: &str, args: &[#engine::value::Value<'a>])
                -> #engine::error::Result<#engine::value::Value<'a>> {
                match (name, args) {
                    #(#arms)*
                    _ => Err(#engine::error::Error::new(
                        #engine::error::ErrorKind::Render,
                        format!("invalid call to exposed method `{name}`"),
                        None,
                    )),
                }
            }

            fn render(
                &self, cx: &#runtime::ComponentContext<'_, '_>, out: &mut #runtime::Output,
            ) -> #engine::error::Result<#runtime::ComponentRender> {
                #render
            }
        }

        impl #ty {
            /// Registration for this component's Blade tag.
            pub const OXBLADE_COMPONENT: #runtime::ComponentRegistration = #runtime::ComponentRegistration {
                name: #name,
                fields: <Self as #engine::Shape>::deserialize_shape,
                construct: #runtime::construct::<Self>,
            };
        }

        #engine::shape::__private::submit! { <#ty>::OXBLADE_COMPONENT }
        #engine::shape::__private::submit! {
            #engine::check::__private::ComponentMetadata {
                registration: <#ty>::OXBLADE_COMPONENT,
                default_view: #checked_view,
                describe: <#ty as #engine::Shape>::serialize_shape,
                fields: #projection!(projected),
                except: &[#(#except),*],
                methods: &[#(#checked_methods),*],
                extra_view_data: #extra_view_data,
            }
        }
    })
}

pub(crate) fn methods(mut item: ItemImpl, engine: &TokenStream) -> syn::Result<TokenStream> {
    concrete_impl(&item)?;
    let ty = item.self_ty.clone();
    let runtime = quote!(#engine::render::components);
    let mut names = Vec::new();
    let mut arms = Vec::new();
    for member in &mut item.items {
        let ImplItem::Fn(method) = member else {
            continue;
        };
        let marked = take_marker(&mut method.attrs, "expose");
        if marked
            || (matches!(method.vis, Visibility::Public(_)) && method.sig.receiver().is_some())
        {
            names.push(method.sig.ident.unraw().to_string());
            arms.push(method_arm(method, &runtime, engine)?);
        }
    }
    Ok(quote! {
        #item
        impl #runtime::MethodReceiver for #ty {
            const METHODS: &'static [&'static str] = &[#(#names),*];

            fn invoke<'a>(&self, name: &str, args: &[#engine::value::Value<'a>])
                -> #engine::error::Result<#engine::value::Value<'a>> {
                match (name, args) {
                    #(#arms)*
                    _ => Err(#engine::error::Error::new(
                        #engine::error::ErrorKind::Render,
                        format!("invalid call to receiver method `{name}`"),
                        None,
                    )),
                }
            }
        }
        impl #ty {
            /// Method adapter registration for this receiver type.
            pub const OXBLADE_METHODS: #runtime::MethodRegistration = #runtime::MethodRegistration {
                type_name: ::core::any::type_name::<Self>,
                names: &[#(#names),*],
                invoke: #runtime::call_method::<Self>,
                wrap: #runtime::wrap_method_receiver::<Self>,
            };
        }
        #engine::shape::__private::submit! { <#ty>::OXBLADE_METHODS }
    })
}

fn take_marker(attrs: &mut Vec<Attribute>, name: &str) -> bool {
    let mut found = false;
    attrs.retain(|attr| {
        let marked = attr
            .path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == name);
        found |= marked;
        !marked
    });
    found
}

fn method_arm(
    method: &ImplItemFn,
    runtime: &TokenStream,
    engine: &TokenStream,
) -> syn::Result<TokenStream> {
    let signature = &method.sig;
    if signature
        .receiver()
        .is_none_or(|receiver| receiver.reference.is_none() || receiver.mutability.is_some())
        || !signature.generics.params.is_empty()
        || signature.asyncness.is_some()
    {
        return Err(syn::Error::new_spanned(
            signature,
            "exposed methods must be synchronous and take &self",
        ));
    }
    let ident = &signature.ident;
    let name = ident.unraw().to_string();
    let mut variables = Vec::new();
    let mut decode = Vec::new();
    let mut arguments = Vec::new();
    for (index, input) in signature.inputs.iter().skip(1).enumerate() {
        let FnArg::Typed(argument) = input else {
            continue;
        };
        let arg = format_ident!("arg_{index}");
        let ty = &*argument.ty;
        if let Type::Reference(reference) = ty {
            if type_name(&reference.elem).is_ok_and(|name| name == "str") {
                decode.push(quote! {
                    let #arg = #arg.as_str().ok_or_else(|| #engine::error::Error::new(
                        #engine::error::ErrorKind::Render, "expected a string argument", None,
                    ))?;
                });
                arguments.push(quote!(#arg));
            } else {
                let inner = &reference.elem;
                decode.push(quote!(let #arg: #inner = #runtime::argument(#arg)?;));
                arguments.push(quote!(&#arg));
            }
        } else {
            decode.push(quote!(let #arg: #ty = #runtime::argument(#arg)?;));
            arguments.push(quote!(#arg));
        }
        variables.push(arg);
    }
    let call = call_result(method, quote!(self.#ident(#(#arguments),*)));
    Ok(quote! {
        (#name, [#(#variables),*]) => { #(#decode)* #runtime::serialize_value(#call) }
    })
}

fn call_result(method: &ImplItemFn, call: TokenStream) -> TokenStream {
    if let ReturnType::Type(_, ty) = &method.sig.output
        && type_name(ty).is_ok_and(|name| name == "Result")
    {
        return quote!(#call?);
    }
    call
}

fn view_args(method: &ImplItemFn) -> syn::Result<Vec<TokenStream>> {
    method
        .sig
        .inputs
        .iter()
        .skip(1)
        .map(|arg| {
            let FnArg::Typed(arg) = arg else {
                return Err(syn::Error::new_spanned(arg, "expected &self first"));
            };
            let Type::Reference(ty) = &*arg.ty else {
                return Err(syn::Error::new_spanned(
                    arg,
                    "view context and services must be references",
                ));
            };
            let name = type_name(&ty.elem)?;
            Ok(if name == "ComponentContext" {
                quote!(cx)
            } else if name == "Slots" {
                quote!(&cx.slots())
            } else if name == "AttributeBag" {
                quote!(cx.attributes())
            } else {
                let ty = &ty.elem;
                quote!(&cx.service::<#ty>()?)
            })
        })
        .collect()
}

fn render_hook(method: &ImplItemFn, runtime: &TokenStream) -> syn::Result<TokenStream> {
    let inputs: Vec<_> = method.sig.inputs.iter().skip(1).collect();
    Ok(match inputs.as_slice() {
        [_, _] => {
            let call = call_result(method, quote!(self.render(cx, out)));
            quote! { #call; Ok(#runtime::ComponentRender::Direct) }
        }
        [] | [_] => {
            let arguments = inputs.first().map(|arg| {
                if let FnArg::Typed(arg) = arg
                    && let Type::Reference(ty) = &*arg.ty
                    && type_name(&ty.elem).is_ok_and(|name| name == "ComponentContext")
                {
                    return quote!(cx);
                }
                quote!(cx.data())
            });
            let call = call_result(method, quote!(self.render(#arguments)));
            quote!(#runtime::render_output(#call, cx.data(), out))
        }
        _ => {
            return Err(syn::Error::new_spanned(
                method,
                "render takes data or a component context and output",
            ));
        }
    })
}

fn kebab(name: &str) -> String {
    let mut result = String::new();
    for (index, ch) in name.chars().enumerate() {
        if index != 0 && ch.is_uppercase() {
            result.push('-');
        }
        result.extend(ch.to_lowercase());
    }
    result
}
