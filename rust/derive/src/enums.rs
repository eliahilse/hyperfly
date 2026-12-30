//! `#[derive(Typed)]` on an enum.

use crate::attrs::{Attrs, Place, Rule};
use crate::record::{check_name, Access, Record};
use crate::Target;
use proc_macro2::{Literal, TokenStream};
use quote::quote;
use syn::ext::IdentExt;
use syn::{DataEnum, Error, Fields, Ident, Result, Type};

enum Content<'t> {
    Unit,
    Newtype(Box<Type>),
    Record(Record<'t>),
}

struct Variant<'t> {
    ident: Ident,
    name: String,
    blank: bool,
    content: Content<'t>,
}

#[derive(PartialEq)]
enum Form {
    /// Names only.
    Plain,
    /// Told apart by a field.
    Tagged,
    /// Told apart by the kind of value.
    Untagged,
}

/// Converted fields of different variants need different numbers.
const VARIANT: usize = 1 << 16;

pub fn expand(target: &Target, data: DataEnum) -> Result<TokenStream> {
    let attrs = &target.attrs;
    attrs.check_place(Place::Enum, &format!("the enum `{}`", target.ident))?;
    if let (Some(tag), true) = (&attrs.tag, attrs.untagged) {
        return Err(Error::new_spanned(
            tag,
            format!(
                "serde attributes `tag` and `untagged` on the enum `{}` exclude each other",
                target.ident
            ),
        ));
    }
    let mut variants = Vec::new();
    let mut skipped = Vec::new();
    for variant in &data.variants {
        let own = Attrs::parse(&variant.attrs)?;
        let ident = variant.ident.clone();
        if own.skip {
            skipped.push(ident);
            continue;
        }
        let item = format!("variant `{ident}`");
        own.check(&item)?;
        if own.untagged {
            return Err(Error::new_spanned(
                variant,
                "hyperfly has no enum with only some variants tagged",
            ));
        }
        let place = match variant.fields {
            Fields::Named(_) => Place::Record,
            _ => Place::Variant,
        };
        own.check_place(place, &item)?;
        let plain = ident.unraw().to_string();
        let name = match (&own.rename, attrs.rename_all) {
            (Some(name), _) => name.clone(),
            (None, Some(rule)) => Rule::variant(rule, &plain),
            (None, None) => plain,
        };
        let content = match &variant.fields {
            Fields::Unit => Content::Unit,
            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                let inner = Attrs::parse(&fields.unnamed[0].attrs)?;
                let item = format!("the field of variant `{}`", variant.ident);
                inner.check(&item)?;
                inner.check_place(Place::Inner, &item)?;
                Content::Newtype(Box::new(fields.unnamed[0].ty.clone()))
            }
            Fields::Unnamed(fields) => {
                return Err(Error::new_spanned(
                    fields,
                    "a variant of several unnamed fields is a list of mixed types in JSON, which has no schema; name the fields",
                ))
            }
            Fields::Named(fields) => {
                let rule = own.rename_all.or(attrs.rename_all_fields);
                Content::Record(Record::new(target, &fields.named, rule, &own)?)
            }
        };
        if variants.iter().any(|other: &Variant| other.name == name) {
            return Err(Error::new_spanned(
                &variant.ident,
                format!("two variants are named `{name}`"),
            ));
        }
        variants.push(Variant {
            ident,
            name,
            blank: own.blank.is_some(),
            content,
        });
    }
    if variants.is_empty() {
        return Err(Error::new_spanned(
            &target.ident,
            "an enum needs a variant that can be sent",
        ));
    }
    let units = variants
        .iter()
        .all(|variant| matches!(variant.content, Content::Unit));
    let form = match (&attrs.tag, attrs.untagged) {
        (Some(_), _) => Form::Tagged,
        (None, true) => Form::Untagged,
        (None, false) if units => Form::Plain,
        (None, false) => {
            return Err(Error::new_spanned(
                &target.ident,
                "an enum with data needs `#[serde(tag = \"…\")]` or `#[serde(untagged)]`: hyperfly has no form for `{\"Variant\": …}`",
            ))
        }
    };
    check(target, &form, &variants)?;
    Ok(generate(target, &form, &variants, &skipped))
}

fn check(target: &Target, form: &Form, variants: &[Variant]) -> Result<()> {
    if let Some(tag) = &target.attrs.tag {
        check_name(&tag.value(), tag)?;
    }
    if *form == Form::Untagged && variants.len() < 2 {
        return Err(Error::new_spanned(
            &target.ident,
            "an untagged enum of one variant is that variant; use a struct",
        ));
    }
    for variant in variants {
        match (&variant.content, form) {
            (Content::Unit, Form::Untagged) => {
                return Err(Error::new_spanned(
                    &variant.ident,
                    "an untagged variant without data is null in JSON; make the place that holds the enum an `Option`",
                ))
            }
            (Content::Record(record), Form::Tagged) => {
                let tag = target.attrs.tag.as_ref().map(|tag| tag.value());
                if tag.is_some_and(|tag| record.has(&tag)) {
                    return Err(Error::new(
                        record.span(),
                        format!("a field of `{}` has the name of the tag", variant.ident),
                    ));
                }
            }
            _ if variant.name.is_empty() => {
                return Err(Error::new_spanned(&variant.ident, "a variant needs a name"))
            }
            _ => {}
        }
    }
    Ok(())
}

/// The variant to read over: the one with the attribute, else the one with the least in it. A
/// variant that holds the enum itself, called `own`, comes last: its blank value has no end.
fn blank_variant<'v, 't>(variants: &'v [Variant<'t>], own: &Ident) -> &'v Variant<'t> {
    let unit = |variant: &&Variant| matches!(variant.content, Content::Unit);
    let shallow = |variant: &&Variant| match &variant.content {
        Content::Unit => true,
        Content::Newtype(ty) => crate::record::is_shallow(ty),
        Content::Record(record) => record.is_shallow(),
    };
    let other = |variant: &&Variant| match &variant.content {
        Content::Unit => true,
        Content::Newtype(ty) => !crate::record::mentions(&**ty, own),
        Content::Record(record) => !record.mentions(own),
    };
    let marked = variants.iter().find(|variant| variant.blank);
    marked
        .or_else(|| variants.iter().find(unit))
        .or_else(|| variants.iter().find(shallow))
        .or_else(|| variants.iter().find(other))
        .unwrap_or(&variants[0])
}

fn generate(target: &Target, form: &Form, variants: &[Variant], skipped: &[Ident]) -> TokenStream {
    let lib = &target.lib;
    let name = target.ident.unraw().to_string();
    let count = Literal::usize_unsuffixed(variants.len());
    let names = variants.iter().map(|variant| &variant.name);

    let class = match form {
        Form::Plain => quote!(String),
        Form::Tagged => quote!(Object),
        Form::Untagged => quote!(None),
    };
    let node = match form {
        Form::Plain => quote!(#lib::Node::Enum(::std::vec![#(#names.to_owned()),*])),
        Form::Tagged => {
            let tag = &target.attrs.tag;
            let nodes = variants.iter().map(|variant| node(lib, variant));
            quote! {
                #lib::Node::Union {
                    tag: #tag.to_owned(),
                    variants: ::std::vec![
                        #(#lib::Named { name: #names.to_owned(), ty: #nodes }),*
                    ],
                }
            }
        }
        Form::Untagged => {
            let nodes = variants.iter().map(|variant| node(lib, variant));
            quote!(#lib::Node::OneOf(::std::vec![#(#nodes),*]))
        }
    };

    let blank = blank_variant(variants, &target.ident);
    let (blank_value, depths) = {
        let ident = &blank.ident;
        match &blank.content {
            Content::Unit => (quote!(Self::#ident), quote!(&[])),
            Content::Newtype(ty) => (
                quote!(Self::#ident(<#ty as #lib::Typed>::blank())),
                quote!(&[<#ty as #lib::Typed>::BLANK_DEPTH]),
            ),
            Content::Record(record) => (
                record.build_blank(quote!(Self::#ident), None),
                record.depths(),
            ),
        }
    };
    let asserts = asserts(target, form, variants);

    let last = variants.len() - 1;
    let takes = variants.iter().enumerate().map(|(at, variant)| {
        let ident = &variant.ident;
        let pattern = if at == last {
            quote!(_)
        } else {
            let at = Literal::usize_unsuffixed(at);
            quote!(#at)
        };
        let take = match (&variant.content, form) {
            (Content::Unit, Form::Plain) => quote!(Self::#ident),
            // A variant without data is an empty struct, one level deeper than nothing.
            (Content::Unit, _) => quote!(Self::#ident),
            (Content::Newtype(ty), Form::Tagged) => {
                quote!(Self::#ident(#lib::variant::<#ty>(reader)))
            }
            (Content::Newtype(ty), _) => quote!(Self::#ident(<#ty as #lib::Typed>::take(reader))),
            (Content::Record(record), _) => record.take(quote!(Self::#ident)),
        };
        quote!(#pattern => #take,)
    });

    let views = variants.iter().enumerate().map(|(at, variant)| {
        let (at, ident) = (Literal::usize_unsuffixed(at), &variant.ident);
        match (&variant.content, form) {
            (_, Form::Untagged) => quote!(Self::#ident { .. } => #lib::Ref::OneOf(#at, self),),
            (Content::Unit, Form::Plain) => quote!(Self::#ident => #lib::Ref::Member(#at),),
            (Content::Unit, _) => {
                quote!(Self::#ident => #lib::Ref::Union(#at, &#lib::Unit),)
            }
            (Content::Newtype(_), _) => quote! {
                Self::#ident(value) => #lib::Ref::Union(#at, #lib::Fields::as_struct(value)),
            },
            (Content::Record(_), _) => {
                quote!(Self::#ident { .. } => #lib::Ref::Union(#at, self),)
            }
        }
    });

    let typed = target.implement(
        "Typed",
        quote! {
            const CLASS: #lib::Class = #lib::Class::#class;
            const BLANK_DEPTH: usize = {
                #asserts
                #lib::deeper(#depths)
            };

            fn blank() -> Self {
                const { ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0) };
                #blank_value
            }
            fn node(shapes: &mut #lib::Shapes) -> #lib::Node {
                shapes.named::<Self>(#name, |shapes| #node)
            }
            fn read(&mut self, reader: &mut #lib::Reader<'_>) {
                *self = <Self as #lib::Typed>::take(reader);
            }
            fn take(reader: &mut #lib::Reader<'_>) -> Self {
                const { ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0) };
                match reader.variant(#count) {
                    #(#takes)*
                }
            }
            fn view(&self) -> #lib::Ref<'_> {
                match self {
                    #(#views)*
                    #(Self::#skipped { .. } => #lib::Ref::Unfit,)*
                }
            }
        },
    );

    let items = (*form == Form::Untagged).then(|| {
        let arms = variants.iter().map(|variant| {
            let ident = &variant.ident;
            match &variant.content {
                Content::Newtype(_) => quote!(Self::#ident(value) => #lib::Typed::view(value),),
                _ => quote!(Self::#ident { .. } => #lib::Ref::Struct(self),),
            }
        });
        target.implement(
            "Items",
            quote! {
                fn count(&self) -> usize {
                    1
                }
                fn item(&self, _: usize) -> #lib::Ref<'_> {
                    match self {
                        #(#arms)*
                        #(Self::#skipped { .. } => #lib::Ref::Unfit,)*
                    }
                }
            },
        )
    });

    let records = variants.iter().enumerate().filter_map(|(at, variant)| {
        let ident = &variant.ident;
        match &variant.content {
            Content::Record(record) => Some((at * VARIANT, quote!(Self::#ident), record)),
            _ => None,
        }
    });
    let records: Vec<_> = records.collect();
    let shown = (!records.is_empty()).then(|| {
        let tables = records.iter().map(|(_, path, record)| {
            let table = record.table();
            quote!(#path { .. } => const { #table },)
        });
        let views = records.iter().map(|(number, path, record)| {
            let pattern = record.pattern(path.clone());
            let view = record.view(Access::Borrowed, *number);
            quote!(#pattern => #view,)
        });
        target.implement(
            "Struct",
            quote! {
                fn table(&self) -> &'static #lib::Table {
                    match self {
                        #(#tables)*
                        #[allow(unreachable_patterns)]
                        _ => #lib::Table::EMPTY,
                    }
                }
                #[allow(unused_variables)]
                fn at(&self, index: usize) -> #lib::Ref<'_> {
                    match self {
                        #(#views)*
                        #[allow(unreachable_patterns)]
                        _ => #lib::Ref::Absent,
                    }
                }
            },
        )
    });

    let converted: Vec<_> = records
        .iter()
        .filter_map(|(number, path, record)| {
            let arms = record.converted(Access::Borrowed, *number);
            let pattern = record.pattern(path.clone());
            (!arms.is_empty()).then(|| {
                quote! {
                    #[allow(unused_variables)]
                    #pattern => match number {
                        #(#arms)*
                        _ => {}
                    },
                }
            })
        })
        .collect();
    let via = (!converted.is_empty()).then(|| {
        target.implement(
            "Via",
            quote! {
                fn with(&self, number: usize, visit: &mut dyn ::core::ops::FnMut(#lib::Ref<'_>)) {
                    match self {
                        #(#converted)*
                        #[allow(unreachable_patterns)]
                        _ => {}
                    }
                }
            },
        )
    });
    quote!(#typed #items #shown #via)
}

fn node(lib: &TokenStream, variant: &Variant) -> TokenStream {
    match &variant.content {
        Content::Unit => quote!(#lib::Node::Struct(::std::vec::Vec::new())),
        Content::Newtype(ty) => quote!(<#ty as #lib::Typed>::node(shapes)),
        Content::Record(record) => {
            let schema = record.schema();
            quote!(#lib::Node::Struct(#schema))
        }
    }
}

/// What only the compiler can check, because it depends on other types.
fn asserts(target: &Target, form: &Form, variants: &[Variant]) -> TokenStream {
    let lib = &target.lib;
    match form {
        Form::Plain => TokenStream::new(),
        Form::Tagged => {
            let tag = &target.attrs.tag;
            let structs = variants.iter().flat_map(|variant| match &variant.content {
                Content::Unit => Vec::new(),
                Content::Newtype(ty) => vec![&**ty],
                Content::Record(record) => record.flat_types().collect(),
            });
            quote! {
                #(::core::assert!(
                    !#lib::holds(<#structs as #lib::Fields>::NAMES, #tag),
                    "a variant of a tagged enum has a field with the name of the tag"
                );)*
            }
        }
        Form::Untagged => {
            let classes = variants.iter().map(|variant| match &variant.content {
                Content::Newtype(ty) => quote!(<#ty as #lib::Typed>::CLASS),
                _ => quote!(#lib::Class::Object),
            });
            quote! {
                ::core::assert!(
                    #lib::distinct(&[#(#classes),*]),
                    "an untagged enum needs variants that differ in JSON: at most one each of \
                     boolean, number, string or bytes, list and object, and none that can be null"
                );
            }
        }
    }
}
