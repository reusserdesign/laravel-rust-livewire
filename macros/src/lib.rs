//! The procedural macros of [laravel-rust-livewire](https://github.com/reusserdesign/laravel-rust-livewire).
//! Use them through the `livewire` crate, which re-exports them: `#[livewire::component]` and
//! `#[derive(livewire::Properties)]`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote, quote_spanned};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{
    Attribute, Data, DeriveInput, Error, Expr, ExprLit, FnArg, ImplItem, ImplItemFn, ItemImpl, Lit, LitStr, Meta, Pat,
    ReturnType, Token, Type, Visibility,
};

/// Marks the properties of a component's struct: `#[locked]` fields can't be changed from the
/// browser, as `#[Locked]` does in PHP.
///
/// ```ignore
/// #[derive(Default, Serialize, Deserialize, livewire::Properties)]
/// pub struct EditPost {
///     #[locked]
///     pub id: i64,
///     pub title: String,
/// }
/// ```
#[proc_macro_derive(Properties, attributes(locked))]
pub fn derive_properties(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);
    properties(&input).unwrap_or_else(Error::into_compile_error).into()
}

fn properties(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "`Properties` can only be derived for a struct",
        ));
    };
    let rename_all = serde_value(&input.attrs, "rename_all")?;
    let mut locked = Vec::new();
    let mut assigned = Vec::new();
    for field in &data.fields {
        if let Some(ident) = &field.ident
            && !serde_flag(&field.attrs, &["skip", "skip_deserializing"])?
        {
            assigned.push(ident.clone());
        }
    }
    for field in &data.fields {
        if !field.attrs.iter().any(|attr| attr.path().is_ident("locked")) {
            continue;
        }
        let Some(ident) = &field.ident else {
            return Err(Error::new_spanned(field, "`#[locked]` needs a named field"));
        };
        let wire_name = match serde_value(&field.attrs, "rename")? {
            Some(renamed) => renamed,
            None => {
                let raw = ident.to_string();
                let raw = raw.trim_start_matches("r#");
                match &rename_all {
                    Some(rule) => rename(raw, rule),
                    None => raw.to_owned(),
                }
            }
        };
        locked.push(wire_name);
    }

    let restore = match &data.fields {
        syn::Fields::Named(_) => quote! {
            fn restore_properties(&mut self, state: ::livewire::__private::State) -> ::livewire::__private::laravel::Result<()>
            where
                Self: ::livewire::__private::serde::de::DeserializeOwned + ::core::marker::Sized,
            {
                let fresh: Self = ::livewire::__private::from_state(state)?;
                #[allow(clippy::needless_update)]
                let Self { #(#assigned,)* .. } = fresh;
                #(self.#assigned = #assigned;)*
                ::core::result::Result::Ok(())
            }
        },
        _ => quote! {},
    };

    Ok(quote! {
        impl #impl_generics ::livewire::Properties for #name #ty_generics #where_clause {
            const LOCKED: &'static [&'static str] = &[#(#locked),*];

            #restore
        }
    })
}

/// Whether a field's `#[serde(...)]` sets one of `flags`, such as `skip`.
fn serde_flag(attrs: &[Attribute], flags: &[&str]) -> syn::Result<bool> {
    let mut found = false;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if flags.iter().any(|flag| meta.path.is_ident(flag)) {
                found = true;
            }
            if meta.input.peek(Token![=]) {
                let _: Expr = meta.value()?.parse()?;
            } else if meta.input.peek(syn::token::Paren) {
                let _content;
                syn::parenthesized!(_content in meta.input);
                let _: TokenStream2 = _content.parse()?;
            }
            Ok(())
        })?;
    }
    Ok(found)
}

/// The value of `#[serde(key = "...")]`, if an attribute sets it.
fn serde_value(attrs: &[Attribute], key: &str) -> syn::Result<Option<String>> {
    let mut found = None;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident(key) {
                if let Ok(value) = meta.value() {
                    let lit: LitStr = value.parse()?;
                    found = Some(lit.value());
                }
            } else if meta.input.peek(Token![=]) {
                let _: Expr = meta.value()?.parse()?;
            } else if meta.input.peek(syn::token::Paren) {
                let _content;
                syn::parenthesized!(_content in meta.input);
                let _: TokenStream2 = _content.parse()?;
            }
            Ok(())
        })?;
    }
    Ok(found)
}

/// A field name renamed as serde's `rename_all` does.
fn rename(field: &str, rule: &str) -> String {
    let words: Vec<&str> = field.split('_').filter(|word| !word.is_empty()).collect();
    let capitalize = |word: &str| {
        let mut chars = word.chars();
        chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect::<String>())
            .unwrap_or_default()
    };
    match rule {
        "lowercase" => field.to_lowercase(),
        "UPPERCASE" | "SCREAMING_SNAKE_CASE" => field.to_uppercase(),
        "PascalCase" => words.iter().map(|word| capitalize(word)).collect(),
        "camelCase" => words
            .iter()
            .enumerate()
            .map(|(index, word)| {
                if index == 0 {
                    (*word).to_owned()
                } else {
                    capitalize(word)
                }
            })
            .collect(),
        "kebab-case" => words.join("-"),
        "SCREAMING-KEBAB-CASE" => words.join("-").to_uppercase(),
        _ => field.to_owned(),
    }
}

/// Turns an `impl` block into a Livewire component: its `pub` methods become actions the browser
/// may call, and methods named after Livewire's lifecycle hooks run as hooks.
///
/// ```ignore
/// #[derive(Default, Serialize, Deserialize, livewire::Properties)]
/// pub struct Counter {
///     pub count: i64,
/// }
///
/// #[livewire::component]
/// impl Counter {
///     pub fn increment(&mut self) {
///         self.count += 1;
///     }
/// }
/// ```
///
/// The attribute takes `lazy`, `lazy = "on-load"`, `layout = "..."`, `title = "..."`,
/// `view = "..."`, and `template = "..."`. Methods may be marked `#[computed]`, `#[on("event")]`,
/// and `#[renderless]`.
#[proc_macro_attribute]
pub fn component(args: TokenStream, input: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(args as ComponentArgs);
    let item = syn::parse_macro_input!(input as ItemImpl);
    expand_component(args, item)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

#[derive(Default)]
struct ComponentArgs {
    lazy: Option<bool>,
    lazy_on_load: bool,
    layout: Option<LitStr>,
    title: Option<LitStr>,
    view: Option<LitStr>,
    template: Option<Expr>,
}

impl Parse for ComponentArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut args = Self::default();
        let metas = Punctuated::<Meta, Token![,]>::parse_terminated(input)?;
        for meta in metas {
            match &meta {
                Meta::Path(path) if path.is_ident("lazy") => args.lazy = Some(true),
                Meta::NameValue(pair) => {
                    let key = pair.path.get_ident().map(ToString::to_string).unwrap_or_default();
                    let string = || match &pair.value {
                        Expr::Lit(ExprLit { lit: Lit::Str(lit), .. }) => Ok(lit.clone()),
                        other => Err(Error::new_spanned(other, format!("`{key}` takes a string"))),
                    };
                    match key.as_str() {
                        "lazy" => match &pair.value {
                            Expr::Lit(ExprLit {
                                lit: Lit::Bool(lit), ..
                            }) => args.lazy = Some(lit.value),
                            Expr::Lit(ExprLit { lit: Lit::Str(lit), .. }) if lit.value() == "on-load" => {
                                args.lazy = Some(true);
                                args.lazy_on_load = true;
                            }
                            other => {
                                return Err(Error::new_spanned(
                                    other,
                                    "`lazy` takes `true`, `false`, or \"on-load\"",
                                ));
                            }
                        },
                        "layout" => args.layout = Some(string()?),
                        "title" => args.title = Some(string()?),
                        "view" => args.view = Some(string()?),
                        "template" => args.template = Some(pair.value.clone()),
                        _ => return Err(Error::new_spanned(&pair.path, "unknown component option")),
                    }
                }
                other => return Err(Error::new_spanned(other, "unknown component option")),
            }
        }
        Ok(args)
    }
}

/// Hooks that run by name, and are never actions.
const HOOKS: &[&str] = &[
    "mount",
    "boot",
    "booted",
    "hydrate",
    "dehydrate",
    "updating",
    "updated",
    "rendering",
    "rendered",
    "exception",
];

/// Prefixes of property-specific hooks, such as `updated_title`.
const HOOK_PREFIXES: &[&str] = &["updating_", "updated_", "hydrate_", "dehydrate_"];

/// Methods with a meaning of their own, which are never actions.
const RESERVED: &[&str] = &["render", "placeholder", "title", "rules", "messages"];

fn is_hook(name: &str) -> bool {
    HOOKS.contains(&name) || HOOK_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

struct Method {
    item: ImplItemFn,
    computed: bool,
    renderless: bool,
    events: Vec<LitStr>,
}

fn expand_component(args: ComponentArgs, mut item: ItemImpl) -> syn::Result<TokenStream2> {
    if let Some((_, path, _)) = &item.trait_ {
        return Err(Error::new_spanned(
            path,
            "`#[livewire::component]` goes on the type's own `impl` block",
        ));
    }

    let mut methods = Vec::new();
    for impl_item in &mut item.items {
        let ImplItem::Fn(function) = impl_item else { continue };
        let mut method = Method {
            item: function.clone(),
            computed: false,
            renderless: false,
            events: Vec::new(),
        };
        let mut kept = Vec::new();
        for attr in function.attrs.drain(..) {
            if attr.path().is_ident("computed") {
                method.computed = true;
            } else if attr.path().is_ident("renderless") {
                method.renderless = true;
            } else if attr.path().is_ident("on") {
                let events = attr.parse_args_with(Punctuated::<LitStr, Token![,]>::parse_terminated)?;
                if events.is_empty() {
                    return Err(Error::new_spanned(
                        attr,
                        "`#[on]` names at least one event, as `#[on(\"post-created\")]`",
                    ));
                }
                method.events.extend(events);
            } else {
                kept.push(attr);
            }
        }
        function.attrs = kept;
        method.item.attrs.clone_from(&function.attrs);
        methods.push(method);
    }

    let self_ty = &item.self_ty;
    let (impl_generics, _, where_clause) = item.generics.split_for_impl();

    let mut actions = Vec::new();
    let mut hooks = Vec::new();
    let mut computed = Vec::new();
    let mut listeners = Vec::new();
    let mut renderless = Vec::new();
    let mut render = None;
    let mut placeholder = None;
    let mut title_method = None;

    for method in &methods {
        let name = method.item.sig.ident.to_string();
        let name = name.trim_start_matches("r#");
        if method.computed {
            computed.push(call_computed(method, self_ty)?);
            continue;
        }
        if is_hook(name) {
            hooks.push(call_hook(method, name, self_ty)?);
            continue;
        }
        match name {
            "render" => {
                render = Some(call_render(method, self_ty)?);
                continue;
            }
            "placeholder" => {
                placeholder = Some(call_render(method, self_ty)?);
                continue;
            }
            "title" => {
                title_method = Some(call_title(method, self_ty)?);
                continue;
            }
            _ if RESERVED.contains(&name) => continue,
            _ => {}
        }
        for event in &method.events {
            listeners.push(quote! { (#event, #name) });
        }
        if !matches!(method.item.vis, Visibility::Public(_)) {
            if !method.events.is_empty() {
                return Err(Error::new_spanned(
                    &method.item.sig.ident,
                    "a method marked `#[on]` must be `pub`, since events call it as an action",
                ));
            }
            continue;
        }
        if method.renderless {
            renderless.push(name.to_owned());
        }
        actions.push(call_action(method, name, self_ty)?);
    }

    let lazy = args.lazy.unwrap_or(false);
    let lazy_on_load = args.lazy_on_load;
    let layout = match &args.layout {
        Some(layout) => quote! { ::core::option::Option::Some(::std::string::String::from(#layout)) },
        None => quote! { ::core::option::Option::None },
    };
    let title = match (title_method, &args.title) {
        (Some(call), _) => call,
        (None, Some(title)) => quote! { ::core::option::Option::Some(::std::string::String::from(#title)) },
        (None, None) => quote! { ::core::option::Option::None },
    };

    let render_body = match (render, &args.template, &args.view) {
        (Some(call), _, _) => call,
        (None, Some(template), _) => {
            quote! { ::core::result::Result::Ok(::livewire::template(#template)) }
        }
        (None, None, Some(view)) => quote! { ::core::result::Result::Ok(::livewire::view(#view)) },
        (None, None, None) => quote! { ::core::result::Result::Ok(::livewire::Render::Default) },
    };
    let placeholder_body = match placeholder {
        Some(call) => quote! { (#call).map(::core::option::Option::Some) },
        None => quote! { ::core::result::Result::Ok(::core::option::Option::None) },
    };

    Ok(quote! {
        #item

        impl #impl_generics ::livewire::Component for #self_ty #where_clause {
            fn state(&self) -> ::livewire::__private::laravel::Result<::livewire::__private::State> {
                ::livewire::__private::to_state(self)
            }

            fn restore(&mut self, state: ::livewire::__private::State) -> ::livewire::__private::laravel::Result<()> {
                <Self as ::livewire::Properties>::restore_properties(self, state)
            }

            fn locked(&self) -> ::std::vec::Vec<::std::string::String> {
                <Self as ::livewire::Properties>::LOCKED.iter().map(|name| (*name).to_owned()).collect()
            }

            fn listeners(&self) -> ::std::vec::Vec<(::std::string::String, ::std::string::String)> {
                [#(#listeners),*].iter().map(|(event, method): &(&str, &str)| ((*event).to_owned(), (*method).to_owned())).collect()
            }

            fn lazy(&self) -> ::livewire::Lazy {
                ::livewire::Lazy::from_flags(#lazy, #lazy_on_load)
            }

            fn layout(&self) -> ::core::option::Option<::std::string::String> {
                #layout
            }

            fn title(&self) -> ::core::option::Option<::std::string::String> {
                #title
            }

            fn renderless(&self, method: &str) -> bool {
                [#(#renderless),*].contains(&method)
            }

            #[allow(unused_variables, unused_mut, clippy::let_unit_value, clippy::unit_arg)]
            fn call<'a>(
                &'a mut self,
                method: &'a str,
                cx: ::livewire::Invocation<'a>,
            ) -> impl ::core::future::Future<Output = ::livewire::__private::laravel::Result<::livewire::Called>> + ::core::marker::Send + 'a {
                async move {
                    let ::livewire::Invocation { wire, request, args, error } = cx;
                    match method {
                        #(#actions)*
                        _ => ::core::result::Result::Ok(::livewire::Called::NotFound),
                    }
                }
            }

            #[allow(unused_variables, unused_mut, clippy::let_unit_value, clippy::unit_arg)]
            fn hook<'a>(
                &'a mut self,
                hook: &'a str,
                cx: ::livewire::Invocation<'a>,
            ) -> impl ::core::future::Future<Output = ::livewire::__private::laravel::Result<bool>> + ::core::marker::Send + 'a {
                async move {
                    let ::livewire::Invocation { wire, request, args, error } = cx;
                    match hook {
                        #(#hooks)*
                        _ => ::core::result::Result::Ok(false),
                    }
                }
            }

            #[allow(unused_variables, unused_mut, clippy::let_unit_value)]
            fn computed<'a>(
                &'a mut self,
                cx: ::livewire::Invocation<'a>,
            ) -> impl ::core::future::Future<Output = ::livewire::__private::laravel::Result<::livewire::__private::State>> + ::core::marker::Send + 'a {
                async move {
                    let ::livewire::Invocation { wire, request, args, error } = cx;
                    let mut values = ::livewire::__private::State::new();
                    #(#computed)*
                    ::core::result::Result::Ok(values)
                }
            }

            #[allow(unused_variables, unused_mut)]
            fn render<'a>(
                &'a mut self,
                cx: ::livewire::Invocation<'a>,
            ) -> impl ::core::future::Future<Output = ::livewire::__private::laravel::Result<::livewire::Render>> + ::core::marker::Send + 'a {
                async move {
                    let ::livewire::Invocation { wire, request, args, error } = cx;
                    #render_body
                }
            }

            #[allow(unused_variables, unused_mut)]
            fn placeholder<'a>(
                &'a mut self,
                cx: ::livewire::Invocation<'a>,
            ) -> impl ::core::future::Future<Output = ::livewire::__private::laravel::Result<::core::option::Option<::livewire::Render>>> + ::core::marker::Send + 'a {
                async move {
                    let ::livewire::Invocation { wire, request, args, error } = cx;
                    #placeholder_body
                }
            }
        }
    })
}

/// What one of a method's parameters receives.
enum Param {
    /// `&mut Wire` or `&Wire`.
    Wire { mutable: bool },
    /// `&Request`.
    Request,
    /// `Params` or `&Params`: every mount parameter.
    Params { by_ref: bool },
    /// `&Error` or `Error`: the error an `exception` hook handles.
    Error { by_ref: bool },
    /// A value from the call's arguments, by position or by name.
    Value { name: String, ty: Box<Type>, by_ref: bool },
}

fn last_ident(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.path.segments.last().map(|segment| segment.ident.to_string()),
        Type::Group(group) => last_ident(&group.elem),
        Type::Paren(paren) => last_ident(&paren.elem),
        _ => None,
    }
}

fn params(function: &ImplItemFn) -> syn::Result<(Vec<Param>, bool)> {
    let mut params = Vec::new();
    let mut has_receiver = false;
    for input in &function.sig.inputs {
        match input {
            FnArg::Receiver(receiver) => {
                if receiver.reference.is_none() {
                    return Err(Error::new_spanned(
                        receiver,
                        "component methods take `&self` or `&mut self`",
                    ));
                }
                has_receiver = true;
            }
            FnArg::Typed(typed) => {
                let name = match &*typed.pat {
                    Pat::Ident(ident) => ident.ident.to_string().trim_start_matches('_').to_owned(),
                    _ => String::new(),
                };
                let (inner, by_ref, mutable) = match &*typed.ty {
                    Type::Reference(reference) => ((*reference.elem).clone(), true, reference.mutability.is_some()),
                    other => (other.clone(), false, false),
                };
                let param = match last_ident(&inner).as_deref() {
                    Some("Wire") if by_ref => Param::Wire { mutable },
                    Some("Request") if by_ref => Param::Request,
                    Some("Params") => Param::Params { by_ref },
                    Some("Error") => Param::Error { by_ref },
                    _ => {
                        let ty = if by_ref { owned(&inner) } else { inner };
                        Param::Value {
                            name,
                            ty: Box::new(ty),
                            by_ref,
                        }
                    }
                };
                params.push(param);
            }
        }
    }
    if !has_receiver {
        return Err(Error::new_spanned(
            &function.sig,
            "component methods take `&self` or `&mut self` first",
        ));
    }
    Ok((params, function.sig.asyncness.is_some()))
}

/// The owned type a reference parameter is deserialized into: `String` for `&str` and `Vec<T>`
/// for `&[T]`.
fn owned(ty: &Type) -> Type {
    match ty {
        Type::Path(path) if path.path.is_ident("str") => syn::parse_quote!(::std::string::String),
        Type::Slice(slice) => {
            let elem = &slice.elem;
            syn::parse_quote!(::std::vec::Vec<#elem>)
        }
        other => other.clone(),
    }
}

/// The statements that bind a method's arguments, and the expressions that pass them.
fn arguments(params: &[Param]) -> (Vec<TokenStream2>, Vec<TokenStream2>) {
    let values = params
        .iter()
        .filter(|param| matches!(param, Param::Value { .. }))
        .count();
    let single = values == 1;
    let mut bindings = Vec::new();
    let mut passed = Vec::new();
    let mut index = 0usize;
    for (position, param) in params.iter().enumerate() {
        match param {
            Param::Wire { mutable: true } => passed.push(quote! { &mut *wire }),
            Param::Wire { mutable: false } => passed.push(quote! { &*wire }),
            Param::Request => passed.push(quote! { request }),
            Param::Params { by_ref } => {
                let binding = format_ident!("__livewire_params_{}", position);
                bindings.push(quote! { let #binding = ::livewire::__private::params(&args); });
                passed.push(if *by_ref {
                    quote! { &#binding }
                } else {
                    quote! { #binding }
                });
            }
            Param::Error { by_ref } => {
                let binding = format_ident!("__livewire_error_{}", position);
                bindings.push(quote! { let #binding = ::livewire::__private::error(error)?; });
                passed.push(if *by_ref {
                    quote! { &#binding }
                } else {
                    quote! { #binding }
                });
            }
            Param::Value { name, ty, by_ref } => {
                let binding = format_ident!("__livewire_arg_{}", position);
                bindings.push(quote! {
                    let #binding: #ty = ::livewire::__private::arg(&args, #index, #name, #single)?;
                });
                passed.push(if *by_ref {
                    quote! { &#binding }
                } else {
                    quote! { #binding }
                });
                index += 1;
            }
        }
    }
    (bindings, passed)
}

/// Whether a return type is a `Result`, and whether its value is a `Redirect`.
fn returns(sig: &syn::Signature) -> (bool, bool) {
    let ReturnType::Type(_, ty) = &sig.output else {
        return (false, false);
    };
    match last_ident(ty).as_deref() {
        Some("Result") => {
            let redirect = match &**ty {
                Type::Path(path) => path.path.segments.last().is_some_and(|segment| match &segment.arguments {
                    syn::PathArguments::AngleBracketed(args) => args.args.first().is_some_and(|arg| {
                        matches!(arg, syn::GenericArgument::Type(inner) if last_ident(inner).as_deref() == Some("Redirect"))
                    }),
                    _ => false,
                }),
                _ => false,
            };
            (true, redirect)
        }
        Some("Redirect") => (false, true),
        _ => (false, false),
    }
}

fn invoke(method: &Method, self_ty: &Type) -> syn::Result<(Vec<TokenStream2>, TokenStream2)> {
    let (params, is_async) = params(&method.item)?;
    let (bindings, passed) = arguments(&params);
    let ident = &method.item.sig.ident;
    let span = ident.span();
    // A qualified path finds the type's own method before the `Component` method of the same
    // name, such as `render`.
    let call = if is_async {
        quote_spanned! {span=> <#self_ty>::#ident(self, #(#passed),*).await }
    } else {
        quote_spanned! {span=> <#self_ty>::#ident(self, #(#passed),*) }
    };
    Ok((bindings, call))
}

fn call_action(method: &Method, name: &str, self_ty: &Type) -> syn::Result<TokenStream2> {
    let (bindings, call) = invoke(method, self_ty)?;
    let (result, redirect) = returns(&method.item.sig);
    let value = match (result, redirect) {
        (true, true) => quote! {
            match #call {
                ::core::result::Result::Ok(redirect) => ::livewire::__private::redirected(wire, redirect),
                ::core::result::Result::Err(error) => ::core::result::Result::Err(::core::convert::Into::into(error)),
            }
        },
        (true, false) => quote! {
            match #call {
                ::core::result::Result::Ok(value) => ::livewire::__private::returned(value),
                ::core::result::Result::Err(error) => ::core::result::Result::Err(::core::convert::Into::into(error)),
            }
        },
        (false, true) => quote! {{
            let redirect = #call;
            ::livewire::__private::redirected(wire, redirect)
        }},
        (false, false) => quote! {{
            let value = #call;
            ::livewire::__private::returned(value)
        }},
    };
    Ok(quote! {
        #name => {
            #(#bindings)*
            #value
        }
    })
}

fn call_hook(method: &Method, name: &str, self_ty: &Type) -> syn::Result<TokenStream2> {
    let (bindings, call) = invoke(method, self_ty)?;
    let (result, _) = returns(&method.item.sig);
    let run = if result {
        quote! {
            if let ::core::result::Result::Err(error) = #call {
                return ::core::result::Result::Err(::core::convert::Into::into(error));
            }
        }
    } else {
        quote! { let _ = #call; }
    };
    Ok(quote! {
        #name => {
            #(#bindings)*
            #run
            ::core::result::Result::Ok(true)
        }
    })
}

fn call_computed(method: &Method, self_ty: &Type) -> syn::Result<TokenStream2> {
    let (bindings, call) = invoke(method, self_ty)?;
    let (result, _) = returns(&method.item.sig);
    let name = method.item.sig.ident.to_string();
    let value = if result {
        quote! { match #call {
            ::core::result::Result::Ok(value) => value,
            ::core::result::Result::Err(error) => return ::core::result::Result::Err(::core::convert::Into::into(error)),
        } }
    } else {
        call
    };
    Ok(quote! {{
        #(#bindings)*
        let value = #value;
        values.insert(::std::string::String::from(#name), ::livewire::__private::to_value(&value)?);
    }})
}

fn call_render(method: &Method, self_ty: &Type) -> syn::Result<TokenStream2> {
    let (bindings, call) = invoke(method, self_ty)?;
    let (result, _) = returns(&method.item.sig);
    let value = if result {
        quote! { match #call {
            ::core::result::Result::Ok(value) => value,
            ::core::result::Result::Err(error) => return ::core::result::Result::Err(::core::convert::Into::into(error)),
        } }
    } else {
        call
    };
    Ok(quote! {{
        #(#bindings)*
        let rendered = #value;
        ::core::result::Result::Ok(::core::convert::Into::<::livewire::Render>::into(rendered))
    }})
}

fn call_title(method: &Method, self_ty: &Type) -> syn::Result<TokenStream2> {
    if method.item.sig.asyncness.is_some() || method.item.sig.inputs.len() != 1 {
        return Err(Error::new_spanned(
            &method.item.sig,
            "`title` takes only `&self` and returns the title, as `fn title(&self) -> String`",
        ));
    }
    let ident = &method.item.sig.ident;
    Ok(quote! {
        ::core::option::Option::Some(::std::string::ToString::to_string(&<#self_ty>::#ident(self)))
    })
}
