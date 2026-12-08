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
pub(crate) struct MethodsOptions {
    native: bool,
}

impl Parse for MethodsOptions {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Ok(Self::default());
        }
        let flag: Ident = input.parse()?;
        if flag != "native" {
            return Err(syn::Error::new(flag.span(), "expected `native`"));
        }
        if !input.is_empty() {
            return Err(input.error("unexpected token after `native`"));
        }
        Ok(Self { native: true })
    }
}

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
        #engine::__oxblade_submit_check_metadata! {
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
        }
    })
}

pub(crate) fn methods(
    options: MethodsOptions,
    mut item: ItemImpl,
    engine: &TokenStream,
) -> syn::Result<TokenStream> {
    if item.trait_.is_some()
        || item.generics.type_params().next().is_some()
        || item.generics.const_params().next().is_some()
    {
        return Err(syn::Error::new_spanned(
            &item,
            "expected a concrete or lifetime-only inherent impl",
        ));
    }
    let _ = type_name(&item.self_ty)?;
    let has_lifetimes =
        item.generics.lifetimes().next().is_some() || type_has_non_static_lifetime(&item.self_ty);
    let native = options.native || has_lifetimes;
    let ty = item.self_ty.clone();
    let static_ty = erase_lifetimes_to_static(&ty, None).ok_or_else(|| {
        syn::Error::new_spanned(&ty, "unsupported receiver type for #[oxblade::methods]")
    })?;
    let runtime = quote!(#engine::render::components);
    let (impl_generics, _, where_clause) = item.generics.split_for_impl();
    let mut names = Vec::new();
    let mut arms = Vec::new();
    let mut sig_entries = Vec::new();
    for member in &mut item.items {
        let ImplItem::Fn(method) = member else {
            continue;
        };
        let marked = take_marker(&mut method.attrs, "expose");
        if marked
            || (matches!(method.vis, Visibility::Public(_)) && method.sig.receiver().is_some())
        {
            let name = method.sig.ident.unraw().to_string();
            arms.push(method_arm(method, &runtime, engine)?);
            sig_entries.push(method_signature_entry(&name, method, &static_ty, engine));
            names.push(name);
        }
    }
    let invoke_delegate = if !native {
        quote!(#runtime::call_method::<#static_ty>(cache, value, name, args))
    } else if !has_lifetimes {
        quote!(#runtime::call_native_method::<#static_ty>(cache, value, name, args))
    } else {
        quote!(#runtime::call_borrowed_native_method(cache, value, name, args))
    };
    let wrap_fn = if !native {
        quote!(#runtime::wrap_method_receiver::<#static_ty>)
    } else {
        quote!(#runtime::wrap_native_receiver)
    };
    let receiver_impl = if !native {
        quote! {
            impl #impl_generics #runtime::MethodReceiver for #ty #where_clause {
                const METHODS: &'static [&'static str] = &[#(#names),*];

                fn invoke<'__oxblade_render>(
                    &self,
                    name: &str,
                    args: &[#engine::value::Value<'__oxblade_render>],
                ) -> #engine::error::Result<#engine::value::Value<'__oxblade_render>> {
                    <Self as #runtime::MethodInvoke>::invoke(self, name, args)
                }
            }
        }
    } else {
        TokenStream::new()
    };
    Ok(quote! {
        #item
        impl #impl_generics #runtime::MethodInvoke for #ty #where_clause {
            const METHODS: &'static [&'static str] = &[#(#names),*];

            fn invoke<'__oxblade_render>(
                &self,
                name: &str,
                args: &[#engine::value::Value<'__oxblade_render>],
            ) -> #engine::error::Result<#engine::value::Value<'__oxblade_render>> {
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
        #receiver_impl
        impl #static_ty {
            #[doc(hidden)]
            pub fn __oxblade_invoke<'__oxblade_render>(
                cache: &#runtime::MethodCache<'__oxblade_render>,
                value: &#engine::value::Value<'__oxblade_render>,
                name: &str,
                args: &[#engine::value::Value<'__oxblade_render>],
            ) -> #engine::error::Result<#engine::value::Value<'__oxblade_render>> {
                #invoke_delegate
            }
        }
        impl #impl_generics #ty #where_clause {
            /// Method adapter registration for this receiver type.
            pub const OXBLADE_METHODS: #runtime::MethodRegistration = #runtime::MethodRegistration {
                type_name: ::core::any::type_name::<#static_ty>,
                names: &[#(#names),*],
                invoke: <#static_ty>::__oxblade_invoke,
                wrap: #wrap_fn,
            };
        }
        #engine::shape::__private::submit! { <#static_ty>::OXBLADE_METHODS }
        #engine::__oxblade_submit_check_metadata! {
            #engine::shape::__private::submit! {
                #engine::check::__private::MethodMetadata {
                    type_name: ::core::any::type_name::<#static_ty>,
                    invoke: <#static_ty>::__oxblade_invoke,
                    signatures: |__oxblade_registry| vec![#(#sig_entries),*],
                }
            }
        }
    })
}

fn method_signature_entry(
    name: &str,
    method: &ImplItemFn,
    static_ty: &Type,
    engine: &TokenStream,
) -> TokenStream {
    let params: Vec<_> = method
        .sig
        .inputs
        .iter()
        .skip(1)
        .filter_map(|input| match input {
            FnArg::Typed(argument) => Some(probe_type_desc(
                &argument.ty,
                static_ty,
                engine,
                quote!(#engine::shape::Direction::Deserialize),
            )),
            FnArg::Receiver(_) => None,
        })
        .collect();
    let returns = match &method.sig.output {
        ReturnType::Default => quote!(#engine::shape::TypeDesc::Null),
        ReturnType::Type(_, ty) => {
            if let Some(ok_ty) = unwrap_result_ok_type(ty) {
                probe_type_desc(
                    ok_ty,
                    static_ty,
                    engine,
                    quote!(#engine::shape::Direction::Serialize),
                )
            } else if type_name(ty).is_ok_and(|ident| ident == "Result") {
                quote!(#engine::shape::TypeDesc::Any)
            } else {
                probe_type_desc(
                    ty,
                    static_ty,
                    engine,
                    quote!(#engine::shape::Direction::Serialize),
                )
            }
        }
    };
    quote! {
        (
            #name,
            #engine::check::Signature::new(vec![#(#params),*], #returns),
        )
    }
}

fn unwrap_result_ok_type(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != "Result" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    args.args.iter().find_map(|arg| match arg {
        syn::GenericArgument::Type(ok_ty) => Some(ok_ty),
        _ => None,
    })
}

fn probe_type_desc(
    ty: &Type,
    static_ty: &Type,
    engine: &TokenStream,
    direction: TokenStream,
) -> TokenStream {
    let Some(probed) = erase_lifetimes_to_static(ty, Some(static_ty)) else {
        return quote!(#engine::shape::TypeDesc::Any);
    };
    quote! {{
        #[allow(unused_imports)]
        use #engine::shape::__private::{ProbeShape as _, ProbeShapeFallback as _, ShapeProbe};
        (&&ShapeProbe::<#probed>(::core::marker::PhantomData))
            .probe_shape(__oxblade_registry, #direction)
    }}
}

fn type_has_non_static_lifetime(ty: &Type) -> bool {
    match ty {
        Type::Path(path) => {
            if let Some(qself) = &path.qself
                && type_has_non_static_lifetime(&qself.ty)
            {
                return true;
            }
            path.path.segments.iter().any(|segment| match &segment.arguments {
                syn::PathArguments::AngleBracketed(args) => args.args.iter().any(|arg| match arg {
                    syn::GenericArgument::Lifetime(lt) => lt.ident != "static",
                    syn::GenericArgument::Type(inner) => type_has_non_static_lifetime(inner),
                    syn::GenericArgument::AssocType(assoc) => {
                        type_has_non_static_lifetime(&assoc.ty)
                            || assoc.generics.as_ref().is_some_and(|generics| {
                                generics.args.iter().any(|arg| match arg {
                                    syn::GenericArgument::Lifetime(lt) => lt.ident != "static",
                                    syn::GenericArgument::Type(inner) => {
                                        type_has_non_static_lifetime(inner)
                                    }
                                    _ => false,
                                })
                            })
                    }
                    _ => false,
                }),
                syn::PathArguments::Parenthesized(args) => {
                    args.inputs.iter().any(type_has_non_static_lifetime)
                        || matches!(&args.output, ReturnType::Type(_, out) if type_has_non_static_lifetime(out))
                }
                syn::PathArguments::None => false,
            })
        }
        Type::Reference(reference) => {
            reference
                .lifetime
                .as_ref()
                .is_none_or(|lt| lt.ident != "static")
                || type_has_non_static_lifetime(&reference.elem)
        }
        Type::Slice(slice) => type_has_non_static_lifetime(&slice.elem),
        Type::Array(array) => type_has_non_static_lifetime(&array.elem),
        Type::Tuple(tuple) => tuple.elems.iter().any(type_has_non_static_lifetime),
        Type::Paren(paren) => type_has_non_static_lifetime(&paren.elem),
        Type::Group(group) => type_has_non_static_lifetime(&group.elem),
        Type::Ptr(ptr) => type_has_non_static_lifetime(&ptr.elem),
        _ => false,
    }
}

fn erase_lifetimes_to_static(ty: &Type, self_ty: Option<&Type>) -> Option<Type> {
    match ty {
        Type::Path(path) => {
            if path.qself.is_none()
                && path.path.leading_colon.is_none()
                && path
                    .path
                    .segments
                    .first()
                    .is_some_and(|seg| seg.ident == "Self")
            {
                if path.path.segments.len() == 1 && path.path.segments[0].arguments.is_empty() {
                    return self_ty.cloned();
                }
                return None;
            }
            let mut cloned = path.clone();
            if let Some(qself) = &mut cloned.qself {
                *qself.ty = erase_lifetimes_to_static(&qself.ty, self_ty)?;
            }
            for segment in &mut cloned.path.segments {
                match &mut segment.arguments {
                    syn::PathArguments::None => {}
                    syn::PathArguments::AngleBracketed(args) => {
                        for arg in &mut args.args {
                            match arg {
                                syn::GenericArgument::Lifetime(lt) => {
                                    *lt = syn::parse_quote!('static);
                                }
                                syn::GenericArgument::Type(inner) => {
                                    *inner = erase_lifetimes_to_static(inner, self_ty)?;
                                }
                                syn::GenericArgument::AssocType(assoc) => {
                                    if assoc.generics.is_some() {
                                        return None;
                                    }
                                    assoc.ty = erase_lifetimes_to_static(&assoc.ty, self_ty)?;
                                }
                                syn::GenericArgument::Const(_) => {}
                                _ => return None,
                            }
                        }
                    }
                    syn::PathArguments::Parenthesized(_) => return None,
                }
            }
            Some(Type::Path(cloned))
        }
        Type::Reference(reference) => {
            let mut cloned = reference.clone();
            cloned.lifetime = Some(syn::parse_quote!('static));
            *cloned.elem = erase_lifetimes_to_static(&cloned.elem, self_ty)?;
            Some(Type::Reference(cloned))
        }
        Type::Slice(slice) => {
            let mut cloned = slice.clone();
            *cloned.elem = erase_lifetimes_to_static(&cloned.elem, self_ty)?;
            Some(Type::Slice(cloned))
        }
        Type::Array(array) => {
            let mut cloned = array.clone();
            *cloned.elem = erase_lifetimes_to_static(&cloned.elem, self_ty)?;
            Some(Type::Array(cloned))
        }
        Type::Tuple(tuple) => {
            let mut cloned = tuple.clone();
            for elem in &mut cloned.elems {
                *elem = erase_lifetimes_to_static(elem, self_ty)?;
            }
            Some(Type::Tuple(cloned))
        }
        Type::Paren(paren) => {
            let mut cloned = paren.clone();
            *cloned.elem = erase_lifetimes_to_static(&cloned.elem, self_ty)?;
            Some(Type::Paren(cloned))
        }
        Type::Group(group) => {
            let mut cloned = group.clone();
            *cloned.elem = erase_lifetimes_to_static(&cloned.elem, self_ty)?;
            Some(Type::Group(cloned))
        }
        Type::Ptr(ptr) => {
            let mut cloned = ptr.clone();
            *cloned.elem = erase_lifetimes_to_static(&cloned.elem, self_ty)?;
            Some(Type::Ptr(cloned))
        }
        _ => None,
    }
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
        (#name, [#(#variables),*]) => {
            #(#decode)*
            #[allow(unused_imports)]
            use #runtime::{
                ReturnOwnedMethods as _, ReturnOwnedReceiver as _, ReturnProbe,
                ReturnSerializeValue as _,
            };
            (&&&ReturnProbe(::core::cell::Cell::new(::core::option::Option::Some(#call))))
                .convert_method_return()
        }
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
