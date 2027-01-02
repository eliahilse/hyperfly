#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod attrs;
mod enums;
#[cfg(feature = "json")]
mod json;
mod record;
mod structs;
#[cfg(test)]
mod tests;

use attrs::{Attrs, Fallback, Place};
use proc_macro2::TokenStream;
use quote::{quote, ToTokens};
use syn::ext::IdentExt;
use syn::{parse_quote, Data, DeriveInput, Error, GenericParam, Generics, Ident, Result, Type};

/// Derives [`Typed`](https://docs.rs/hyperfly-core/latest/hyperfly_core/typed/trait.Typed.html)
/// from the serde attributes of a struct or enum, whether or not it also derives the serde traits.
/// A type that is only written, which may borrow, derives [`Encode`](macro@Encode) instead.
///
/// | Rust | schema |
/// |---|---|
/// | struct with named fields | `struct` |
/// | struct of one unnamed field, or `transparent` | that field |
/// | enum of plain variants | `enum` |
/// | enum with `tag = "…"` | `union` |
/// | enum with `tag = "…", content = "…"` | `union`, each variant a `struct` of the one field `content` |
/// | enum with `untagged` | `oneOf` |
///
/// The `tag` and `content` of an enum stand in `#[serde(…)]`, or in `#[hyperfly(…)]` when the JSON
/// of the enum has to stay in the default form of serde, `{"text": …}`, for which there is no
/// schema:
///
/// ```text
/// #[derive(Typed, Serialize, Deserialize)]
/// #[serde(rename_all = "camelCase")]
/// #[hyperfly(tag = "type", content = "value")]
/// enum Run { Text(String), Field(String) }
/// ```
///
/// The schema and the bytes are those that the same words in `#[serde(…)]` give, and the names
/// are still the ones of serde. Its JSON does not change, so what is stored stays readable. The
/// two differ by intent: a peer, such as one in TypeScript, reads `{type: "text", value: "…"}`
/// from a message, and `{"text": "…"}` wherever it gets the JSON of serde instead. An enum that has
/// a `tag`, `content` or `untagged` of serde has a form already, and does not compile with a tag of
/// hyperfly.
///
/// | field | in the schema | when written |
/// |---|---|---|
/// | with `skip_serializing_if` | optional | left out when the predicate holds |
/// | `Option` without it | optional and nullable | null for `None` |
/// | `Option` with `#[hyperfly(required)]` | nullable | null for `None` |
/// | `Option<Option<T>>` with `#[hyperfly(keep_null)]` | optional and nullable | left out for `None`, null for `Some(None)` |
/// | with `default` alone | optional | always there |
/// | any other | required | always there |
///
/// A list, a set and a slice in a `Box`, `Rc` or `Arc` are an `array`, and an array or a tuple is
/// one with a `length`. A tuple of several types is a mixed list, which has no schema; use a struct.
/// `Box`, `Rc`, `Arc` and `Cow<'static, …>` are what they hold. A map has keys that implement
/// [`Key`](https://docs.rs/hyperfly-core/latest/hyperfly_core/typed/trait.Key.html): strings,
/// integers, and types of your own once you say what their text is.
///
/// A field that its predicate has left out reads as its serde default, or as `None` when it is an
/// `Option`. Without either, a message that lacks the field cannot be read: the error is
/// `required`, where serde says that the field is missing, and `#[serde(default)]` is the remedy.
/// That refusal belongs to the Rust type and not to the format. The message is valid under the
/// schema, and a peer or a [`Codec`](https://docs.rs/hyperfly-core/latest/hyperfly_core/struct.Codec.html)
/// reads it.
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
///   [`from_value`](https://docs.rs/hyperfly-core/latest/hyperfly_core/typed/fn.from_value.html)
///   and `to_value` take the JSON of `Type` for the one of the field.
/// - `#[hyperfly(required)]` on an `Option` field: it is always there, and may be null. That is
///   what a `deserialize_with` does that only calls `Option::deserialize`, because serde then
///   reports a missing field.
/// - `#[hyperfly(keep_null)]` on an `Option<Option<T>>` field: `None` is a field that is not
///   there, and `Some(None)` is null. In an `Option<serde_json::Value>` that is `Value::Null`. serde reads null as `None`, unless a `deserialize_with`
///   wraps what it has read in `Some`. A missing field reads as its serde default as always, so
///   with such code the field or the struct needs `#[serde(default)]`. For serde to write the same,
///   add `skip_serializing_if = "Option::is_none"`.
/// - `#[hyperfly(ignore_serde)]` on a field: the attribute does not matter here. `from_value` and
///   `to_value` do not run its code either, and take the JSON of the field's type. Where the code
///   drops, checks or rewrites something, they differ from serde without an error.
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
/// What serde and this derive do not have in common, apart from what the format itself decides:
///
/// - A `None` that its predicate would write, in a field that reads as `None` when it is missing,
///   is left out instead of being written as null. Both read the same.
/// - A type that can be null without being written as `Option<…>`, such as a struct of one `Option`,
///   may have a `Default` that is another value. With `#[serde(default, skip_serializing_if = "…")]`
///   the schema has no null for such a field, so a null that the predicate keeps is the error `type`
///   when it is written. `#[serde(default = "path")]` gives the schema a null. In a type that derives
///   `Encode` alone, a field whose type is a parameter or has no `Default` is not checked: there the
///   null is left out, and the other side reads the default.
/// - A field whose type is a struct of one unnamed `Option` may be missing, like the `Option`,
///   except in `from_value`.
/// - An `f32` is sent as the number it is. JSON text rounds it to fewer digits, so a peer reads
///   0.10000000149011612 here where it reads 0.1 there.
/// - A `HashSet` is written in an order that depends on its elements alone, so that equal sets
///   give equal bytes.
/// - A map that repeats a key is an error, and so is an `Option` of an `Option`, which has two
///   nulls and one JSON form. The latter does not compile, except as a field with `keep_null`.
///
/// The rest is rarely needed:
///
/// - `#[hyperfly(name = "Name")]` on a type: its name as a definition, in place of the Rust one. A
///   type that a schema uses more than once, or that contains itself, is a definition, and its name
///   is part of the fingerprint: without this, renaming the Rust type changes it. A newtype and a
///   type with a conversion are what they hold, so they have a definition, and a use for a name,
///   only when they contain themselves. Two types that say one name are one definition. They need
///   the same schema, or a codec refuses them with
///   [`ErrorCode::Ir`](https://docs.rs/hyperfly-core/latest/hyperfly_core/enum.ErrorCode.html).
/// - `#[hyperfly(blank)]` on a variant, `#[hyperfly(blank = "path")]` on a field or a type: the
///   value that is read over. By itself a type picks an empty one. Say it for a type with
///   `try_from` that has no `Default`, and for an enum the compiler reports a cycle in: every
///   variant it could pick leads back to the enum through another type. A field that may be
///   missing reads as its default or as `None`, and has no use for it.
/// - `#[hyperfly(bound = "T: …")]`: the bounds of the generated code, `T: Typed` by default.
/// - `#[hyperfly(crate = "path")]`: where `hyperfly_core` is.
#[proc_macro_derive(Typed, attributes(serde, hyperfly))]
pub fn derive_typed(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);
    expand(input, true)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Derives [`Encode`](https://docs.rs/hyperfly-core/latest/hyperfly_core/typed/trait.Encode.html)
/// for a type that is only written.
///
/// It takes the attributes of [`Typed`](macro@Typed) and gives the same schema, but none of the
/// code that reads, so the type may borrow: `&'a str`, `&'a [T]`, `&'a T`, `Cow<'a, …>` and other
/// types that derive `Encode`. `Typed` derives `Encode` as well; a type has one of the two.
///
/// Attributes that serde has for reading do not matter here: `deserialize_with`, `alias`,
/// `borrow`, `skip_deserializing`, `from`, `try_from` and the `deserialize` half of a `rename`. A
/// field or variant with `skip_serializing` is not in the schema; on the unnamed field of a variant
/// it does not compile. `into` needs no way back.
///
/// The peer that reads needs the same schema. A type that a schema uses more than once becomes a
/// definition, which has the name of the Rust type. So two types that stand for each other need one
/// name: `#[hyperfly(name = "Paragraph")]` on both `Paragraph` and `ParagraphRef<'a>`.
#[proc_macro_derive(Encode, attributes(serde, hyperfly))]
pub fn derive_encode(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);
    expand(input, false)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Derives [`WriteJson`](https://docs.rs/hyperfly-core/latest/hyperfly_core/json/trait.WriteJson.html)
/// from the serde attributes of a struct or enum: the text is the one that `serde_json` writes for it.
///
/// The [module](https://docs.rs/hyperfly-core/latest/hyperfly_core/json/index.html) lists the
/// attributes. One that is not there does not compile.
#[cfg(feature = "json")]
#[proc_macro_derive(WriteJson, attributes(json, serde))]
pub fn derive_write_json(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);
    json::write_json(input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Derives [`ReadJson`](https://docs.rs/hyperfly-core/latest/hyperfly_core/json/trait.ReadJson.html)
/// from the serde attributes of a struct or enum: it takes the texts that `serde_json` takes for it.
///
/// The [module](https://docs.rs/hyperfly-core/latest/hyperfly_core/json/index.html) lists the
/// attributes. One that is not there does not compile.
#[cfg(feature = "json")]
#[proc_macro_derive(ReadJson, attributes(json, serde))]
pub fn derive_read_json(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);
    json::read_json(input)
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
    /// Whether the type is also read.
    reads: bool,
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

    /// What the type is, as data: `kind` of the library's `Shape` with the name of the type and
    /// `data`.
    fn shape(&self, kind: &str, data: TokenStream) -> TokenStream {
        let lib = &self.lib;
        let kind = Ident::new(kind, proc_macro2::Span::call_site());
        let (text, said) = match &self.attrs.name {
            Some(name) => (
                name.value(),
                quote!(::core::option::Option::Some(const { &#lib::Said::of::<Self>() })),
            ),
            None => (
                self.ident.unraw().to_string(),
                quote!(::core::option::Option::None),
            ),
        };
        quote! {
            fn hyperfly_shape<__HyperflyUse: #lib::Use>() -> &'static #lib::Shape {
                const {
                    &#lib::Shape::#kind(
                        if <__HyperflyUse as #lib::Use>::SCHEMA {
                            ::core::option::Option::Some(const {
                                &#lib::Name {
                                    text: #text,
                                    id: #lib::identity::<Self>,
                                    said: #said,
                                }
                            })
                        } else {
                            ::core::option::Option::None
                        },
                        #data,
                    )
                }
            }
        }
    }

    /// The function that gives the data of `ty`, for the use that `__HyperflyUse` names.
    fn get(&self, ty: &impl ToTokens) -> TokenStream {
        let lib = &self.lib;
        quote!(<#ty as #lib::Encode>::hyperfly_shape::<__HyperflyUse>)
    }

    /// The implementation of a trait for reading, if the type is read.
    fn implement_read(&self, name: &str, body: TokenStream) -> Option<TokenStream> {
        self.reads.then(|| self.implement(name, body))
    }

    /// The type without lifetimes. One that is read has none; for any other one it is a type of
    /// its own, declared by [`Self::finish`], with the identities of the type parameters.
    fn identity(&self) -> TokenStream {
        if self.reads {
            return quote!(Self);
        }
        let lib = &self.lib;
        let arguments = self
            .generics
            .params
            .iter()
            .filter_map(|parameter| match parameter {
                GenericParam::Lifetime(_) => None,
                GenericParam::Type(parameter) => {
                    let ident = &parameter.ident;
                    Some(quote!(<#ident as #lib::Encode>::Identity))
                }
                GenericParam::Const(parameter) => Some(parameter.ident.to_token_stream()),
            });
        quote!(__Identity<#(#arguments),*>)
    }

    /// The generated code with what [`Self::identity`] refers to.
    fn finish(&self, code: TokenStream) -> TokenStream {
        if self.reads {
            return code;
        }
        let types: Vec<_> = self.generics.type_params().map(|t| &t.ident).collect();
        let consts = self.generics.const_params().map(|parameter| {
            let (ident, ty) = (&parameter.ident, &parameter.ty);
            quote!(const #ident: #ty)
        });
        quote! {
            const _: () = {
                #[doc(hidden)]
                pub struct __Identity<#(#types,)* #(#consts),*>(
                    ::core::marker::PhantomData<(#(#types,)*)>,
                );
                #code
            };
        }
    }
}

fn expand(input: DeriveInput, reads: bool) -> Result<TokenStream> {
    let attrs = Attrs::parse(&input.attrs, reads)?;
    attrs.check(&format!("`{}`", input.ident))?;
    let krate = match &attrs.krate {
        Some(path) => path.to_token_stream(),
        None => quote!(::hyperfly_core),
    };
    let lib = quote!(#krate::typed::derive);

    let mut generics = input.generics;
    for parameter in &mut generics.params {
        match parameter {
            GenericParam::Lifetime(lifetime) if reads => {
                return Err(Error::new_spanned(
                    lifetime,
                    "a value that is read owns its data, so the type cannot borrow; derive `Encode` instead of `Typed` for one that is only written",
                ))
            }
            GenericParam::Type(parameter) if attrs.bound.is_none() => {
                parameter.bounds.push(match reads {
                    true => parse_quote!(#lib::Typed),
                    false => parse_quote!(#lib::Encode),
                });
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
        reads,
    };
    Ok(target.finish(generate(&target, input.data)?))
}

fn generate(target: &Target, data: Data) -> Result<TokenStream> {
    let converted = target.attrs.via.is_some() || target.attrs.from.is_some();
    if converted || target.attrs.into.is_some() {
        target
            .attrs
            .check_place(Place::Converted, &format!("`{}`", target.ident))?;
    }
    if let Some(via) = &target.attrs.via {
        return Ok(convert(target, via, false));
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
            return Ok(convert(target, from, *infallible));
        }
        (None, Some(into)) if !target.reads => return Ok(convert(target, into, false)),
        (Some((only, _)), None) | (None, Some(only)) => {
            return Err(Error::new_spanned(
                only,
                "hyperfly needs both directions: `from` or `try_from` together with `into`",
            ))
        }
        (None, None) => {}
    }
    match data {
        Data::Struct(data) => structs::expand(target, data),
        Data::Enum(data) => enums::expand(target, data),
        Data::Union(data) => Err(Error::new_spanned(
            data.union_token,
            "a union does not say which of its fields is set",
        )),
    }
}

/// A type that travels as another one.
fn convert(target: &Target, via: &Type, infallible: bool) -> TokenStream {
    let lib = &target.lib;
    let inner = target.get(via);
    let shape = target.shape(
        "Wrapper",
        quote!(const { &#lib::Wrapper { inner: #inner, kind: #lib::Kind::Via } }),
    );
    let (blank, depth) = match &target.attrs.blank {
        Some(Fallback::Path(path)) => (quote!(#path()), quote!(1)),
        None if infallible => (
            quote!(<Self as ::core::convert::From<#via>>::from(<#via as #lib::Typed>::blank())),
            quote!(1 + <#via as #lib::Typed>::BLANK_DEPTH),
        ),
        _ => (
            quote!(<Self as ::core::default::Default>::default()),
            quote!(1),
        ),
    };
    let identity = target.identity();
    let encode = target.implement(
        "Encode",
        quote! {
            const CLASS: #lib::Class = <#via as #lib::Encode>::CLASS;
            const OWN_NULL: bool = <#via as #lib::Encode>::OWN_NULL;
            type Identity = #identity;

            #shape
            fn view(&self) -> #lib::Ref<'_> {
                const { #lib::assert_via::<#via>() };
                #lib::Ref::Via(self, 0)
            }
            fn null() -> #lib::Ref<'static> {
                <#via as #lib::Encode>::null()
            }
        },
    );
    let typed = target.implement_read(
        "Typed",
        quote! {
            const BLANK_DEPTH: usize = #depth;

            fn blank() -> Self {
                const {
                    #lib::assert_via::<#via>();
                    ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0);
                };
                #blank
            }
            fn read(&mut self, reader: &mut #lib::Reader<'_>) {
                #lib::read_via::<Self, #via>(self, reader);
            }
        },
    );
    let via = target.implement(
        "Via",
        quote! {
            fn with(&self, _: usize, visit: &mut dyn ::core::ops::FnMut(#lib::Ref<'_>)) {
                let value: #via = ::core::convert::Into::into(::core::clone::Clone::clone(self));
                visit(#lib::Encode::view(&value));
            }
        },
    );
    quote!(#encode #typed #via)
}
