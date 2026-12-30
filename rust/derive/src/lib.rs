#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod attrs;
mod enums;
mod record;
mod structs;
#[cfg(test)]
mod tests;

use attrs::{Attrs, Fallback, Place};
use proc_macro2::TokenStream;
use quote::{quote, ToTokens};
use syn::{parse_quote, Data, DeriveInput, Error, GenericParam, Generics, Ident, Result, Type};

/// Derives [`Typed`](https://docs.rs/hyperfly-core/latest/hyperfly_core/typed/trait.Typed.html)
/// from the serde attributes of a struct or enum, whether or not it also derives the serde traits.
///
/// | Rust | schema |
/// |---|---|
/// | struct with named fields | `struct` |
/// | struct of one unnamed field, or `transparent` | that field |
/// | enum of plain variants | `enum` |
/// | enum with `tag = "…"` | `union` |
/// | enum with `untagged` | `oneOf` |
///
/// | field | in the schema | when written |
/// |---|---|---|
/// | with `skip_serializing_if` | optional | left out when the predicate holds |
/// | `Option` without it | optional and nullable | null for `None` |
/// | with `default` alone | optional | always there |
/// | any other | required | always there |
///
/// `rename`, `rename_all`, `rename_all_fields`, `flatten`, `skip`, and `try_from` or `from` with
/// `into` mean what they mean to serde. A schema is closed, so nothing unknown can arrive:
/// `deny_unknown_fields` holds without being said, and a variant with `other` is one like the
/// rest. An attribute the schema cannot express, such as `with`, does not compile until one of
/// these says what to do:
///
/// - `#[hyperfly(via = "Type")]` on a field or type: it travels as `Type`, through
///   `Clone + Into<Type>` and `TryFrom<Type>`. On an `Option<T>` field it converts the `T`. A
///   refused conversion is the error `range`.
/// - `#[hyperfly(ignore_serde)]` on a field: the attribute does not matter here.
/// - `#[hyperfly(null_if_not_finite)]` on an `f64` or `f32` field: NaN and the infinities are
///   written as null. Null reads as NaN, or as `None` in an `Option`.
///
/// The function of a `default = "path"`, here and below, can be called when the field is there or
/// the message turns out to be damaged: a value is made first and read over. It must be cheap and
/// must not panic. The same goes for a `Default` that takes its place.
///
/// Not every field has to travel:
///
/// - `#[hyperfly(skip)]` leaves a field out. A value that is read has the serde default of the
///   field there, else its `Default`, else a blank value.
///   `#[hyperfly(skip = "path")]` calls a function for it.
/// - `#[hyperfly(only(a, b))]` on a struct or variant leaves out all fields but these.
///
/// The rest is rarely needed:
///
/// - `#[hyperfly(blank)]` on a variant, `#[hyperfly(blank = "path")]` on a field or a type: the
///   value that is read over. By itself a type picks an empty one. Say it for a type with
///   `try_from` that has no `Default`, and for an enum the compiler reports a cycle in: every
///   variant it could pick leads back to the enum through another type.
/// - `#[hyperfly(bound = "T: …")]`: the bounds of the generated code, `T: Typed` by default.
/// - `#[hyperfly(crate = "path")]`: where `hyperfly_core` is.
#[proc_macro_derive(Typed, attributes(serde, hyperfly))]
pub fn derive_typed(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);
    expand(input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// What every part of the generated code needs to know about the type.
struct Target {
    ident: Ident,
    generics: Generics,
    attrs: Attrs,
    /// The path of `hyperfly_core::typed::derive`.
    lib: TokenStream,
}

impl Target {
    /// An implementation of a trait of the library for the type.
    fn implement(&self, name: &str, body: TokenStream) -> TokenStream {
        let (lib, ident) = (&self.lib, &self.ident);
        let name = Ident::new(name, proc_macro2::Span::call_site());
        let (parameters, arguments, bounds) = self.generics.split_for_impl();
        quote! {
            #[automatically_derived]
            impl #parameters #lib::#name for #ident #arguments #bounds { #body }
        }
    }
}

fn expand(input: DeriveInput) -> Result<TokenStream> {
    let attrs = Attrs::parse(&input.attrs)?;
    attrs.check(&format!("`{}`", input.ident))?;
    let krate = match &attrs.krate {
        Some(path) => path.to_token_stream(),
        None => quote!(::hyperfly_core),
    };
    let lib = quote!(#krate::typed::derive);

    let mut generics = input.generics;
    for parameter in &mut generics.params {
        match parameter {
            GenericParam::Lifetime(lifetime) => {
                return Err(Error::new_spanned(
                    lifetime,
                    "a value that is read owns its data, so the type cannot borrow",
                ))
            }
            GenericParam::Type(parameter) if attrs.bound.is_none() => {
                parameter.bounds.push(parse_quote!(#lib::Typed));
            }
            _ => {}
        }
    }
    if let Some(bound) = &attrs.bound {
        let clause = generics.make_where_clause();
        clause.predicates.extend(bound.predicates.clone());
    }

    let target = Target {
        ident: input.ident,
        generics,
        attrs,
        lib,
    };
    let converted = target.attrs.via.is_some() || target.attrs.from.is_some();
    if converted || target.attrs.into.is_some() {
        target
            .attrs
            .check_place(Place::Converted, &format!("`{}`", target.ident))?;
    }
    if let Some(via) = &target.attrs.via {
        return Ok(convert(&target, via, false));
    }
    match (&target.attrs.from, &target.attrs.into) {
        (Some((from, infallible)), Some(into)) => {
            let text = |ty: &Type| ty.to_token_stream().to_string();
            if text(from) != text(into) {
                return Err(Error::new_spanned(
                    into,
                    "hyperfly needs one type for both directions",
                ));
            }
            return Ok(convert(&target, from, *infallible));
        }
        (Some((only, _)), None) | (None, Some(only)) => {
            return Err(Error::new_spanned(
                only,
                "hyperfly needs both directions: `from` or `try_from` together with `into`",
            ))
        }
        (None, None) => {}
    }
    match input.data {
        Data::Struct(data) => structs::expand(&target, data),
        Data::Enum(data) => enums::expand(&target, data),
        Data::Union(data) => Err(Error::new_spanned(
            data.union_token,
            "a union does not say which of its fields is set",
        )),
    }
}

/// A type that travels as another one.
fn convert(target: &Target, via: &Type, infallible: bool) -> TokenStream {
    let lib = &target.lib;
    let blank = match &target.attrs.blank {
        Some(Fallback::Path(path)) => quote!(#path()),
        None if infallible => {
            quote!(<Self as ::core::convert::From<#via>>::from(<#via as #lib::Typed>::blank()))
        }
        _ => quote!(<Self as ::core::default::Default>::default()),
    };
    let typed = target.implement(
        "Typed",
        quote! {
            const CLASS: #lib::Class = <#via as #lib::Typed>::CLASS;
            const OWN_NULL: bool = <#via as #lib::Typed>::OWN_NULL;

            fn blank() -> Self {
                const { #lib::assert_via::<#via>() };
                #blank
            }
            fn node(shapes: &mut #lib::Shapes) -> #lib::Node {
                <#via as #lib::Typed>::node(shapes)
            }
            fn read(&mut self, reader: &mut #lib::Reader<'_>) {
                #lib::read_via::<Self, #via>(self, reader);
            }
            fn view(&self) -> #lib::Ref<'_> {
                #lib::Ref::Via(self, 0)
            }
        },
    );
    let via = target.implement(
        "Via",
        quote! {
            fn with(&self, _: usize, visit: &mut dyn ::core::ops::FnMut(#lib::Ref<'_>)) {
                let value: #via = ::core::convert::Into::into(::core::clone::Clone::clone(self));
                visit(#lib::Typed::view(&value));
            }
        },
    );
    quote!(#typed #via)
}
