//! `#[derive(Typed)]` on an enum.

use crate::attrs::{Attrs, Place, Rule};
use crate::record::{check_name, Access, Record};
use crate::Target;
use proc_macro2::{Literal, TokenStream};
use quote::{format_ident, quote, ToTokens};
use syn::ext::IdentExt;
use syn::{DataEnum, Error, Fields, Ident, LitStr, Result, Type};

enum Content<'t> {
    Unit,
    Newtype(Box<Type>),
    /// Several unnamed fields.
    Tuple(Vec<Type>),
    Record(Record<'t>),
}

struct Variant<'t> {
    ident: Ident,
    name: String,
    blank: bool,
    other: bool,
    content: Content<'t>,
}

#[derive(PartialEq)]
enum Form {
    /// Names only.
    Plain,
    /// Told apart by a field beside those of the variant.
    Tagged,
    /// Told apart by a field beside one other, which holds the variant.
    Adjacent,
    /// Told apart by the kind of value.
    Untagged,
}

/// Converted fields of different variants need different numbers.
const VARIANT: usize = 1 << 16;
/// The number of what a variant holds, above those of its fields.
const CONTENT: usize = VARIANT - 1;

pub fn expand(target: &Target, data: DataEnum) -> Result<TokenStream> {
    let attrs = &target.attrs;
    attrs.check_place(Place::Enum, &format!("the enum `{}`", target.ident))?;
    check_words(target)?;
    let mut variants = Vec::new();
    let mut skipped = Vec::new();
    for variant in &data.variants {
        let own = Attrs::parse(&variant.attrs, target.reads)?;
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
            Fields::Unnamed(fields)
                if fields.unnamed.len() == 1
                    || (attrs.content().is_some() && !fields.unnamed.is_empty()) =>
            {
                let item = format!("the field of variant `{}`", variant.ident);
                let mut types = Vec::new();
                for field in &fields.unnamed {
                    let inner = Attrs::parse(&field.attrs, target.reads)?;
                    inner.check(&item)?;
                    inner.check_place(Place::Inner, &item)?;
                    types.push(field.ty.clone());
                }
                match types.pop() {
                    Some(ty) if types.is_empty() => Content::Newtype(Box::new(ty)),
                    last => Content::Tuple(types.into_iter().chain(last).collect()),
                }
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
            other: own.other,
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
    let form = match (attrs.tag(), attrs.untagged) {
        (Some(_), _) if attrs.content().is_some() => Form::Adjacent,
        (Some(_), _) => Form::Tagged,
        (None, true) => Form::Untagged,
        (None, false) if units => Form::Plain,
        (None, false) => {
            return Err(Error::new_spanned(
                &target.ident,
                "an enum with data is externally tagged by serde, as `{\"Variant\": …}`, and hyperfly has \
                 no form for that; add `#[hyperfly(tag = \"type\", content = \"value\")]`, which leaves \
                 its JSON alone, or `#[serde(tag = \"type\", content = \"value\")]`, which changes its \
                 JSON, so that serde no longer reads what is stored in the old form",
            ))
        }
    };
    check(target, &form, &variants)?;
    Ok(generate(target, &form, &variants, &skipped))
}

/// Reports words for the form of the enum that do not go together.
fn check_words(target: &Target) -> Result<()> {
    let attrs = &target.attrs;
    let own = match (&attrs.own_tag, &attrs.own_content) {
        (Some(tag), _) => Some((tag, "tag")),
        (None, Some(content)) => Some((content, "content")),
        (None, None) => None,
    };
    if let Some((word, key)) = own {
        let refuse = |reason: &str| {
            let ident = &target.ident;
            let message = format!("hyperfly attribute `{key}` on the enum `{ident}` {reason}");
            Err(Error::new_spanned(word, message))
        };
        if attrs.serde_tag.is_some() || attrs.serde_content.is_some() {
            return refuse(
                "is for an enum without a tag in its JSON; this one has the `tag` or `content` of \
                 serde, which hyperfly takes",
            );
        }
        if attrs.untagged {
            return refuse(
                "does not go with `#[serde(untagged)]`: the JSON of the enum has no names for its \
                 variants, and hyperfly tells them apart by the kind of value",
            );
        }
        if attrs.own_tag.is_none() {
            return refuse("needs `tag` as well");
        }
    }
    if let (Some(content), None) = (&attrs.serde_content, &attrs.serde_tag) {
        return Err(Error::new_spanned(
            content,
            format!(
                "serde attribute `content` on the enum `{}` needs `tag` as well",
                target.ident
            ),
        ));
    }
    if let (Some(tag), true) = (&attrs.serde_tag, attrs.untagged) {
        return Err(Error::new_spanned(
            tag,
            format!(
                "serde attributes `tag` and `untagged` on the enum `{}` exclude each other",
                target.ident
            ),
        ));
    }
    Ok(())
}

fn check(target: &Target, form: &Form, variants: &[Variant]) -> Result<()> {
    if let Some(tag) = target.attrs.tag() {
        check_name(&tag.value(), tag)?;
        if let Some(content) = target.attrs.content() {
            check_name(&content.value(), content)?;
            if content.value() == tag.value() {
                return Err(Error::new_spanned(
                    content,
                    "the `tag` and the `content` of an enum need two names",
                ));
            }
        }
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
                let tag = target.attrs.tag().map(|tag| tag.value());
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
        Content::Tuple(types) => types.iter().all(crate::record::is_shallow),
        Content::Record(record) => record.is_shallow(),
    };
    let other = |variant: &&Variant| match &variant.content {
        Content::Unit => true,
        Content::Newtype(ty) => !crate::record::mentions(&**ty, own),
        Content::Tuple(types) => !types.iter().any(|ty| crate::record::mentions(ty, own)),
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
    let count = Literal::usize_unsuffixed(variants.len());
    let names = variants.iter().map(|variant| &variant.name);

    let class = match form {
        Form::Plain => quote!(String),
        Form::Tagged | Form::Adjacent => quote!(Object),
        Form::Untagged => quote!(None),
    };
    let held = variants.iter().map(|variant| held(target, form, variant));
    let other = match variants.iter().position(|variant| variant.other) {
        Some(at) => Literal::usize_unsuffixed(at).into_token_stream(),
        None => quote!(#lib::NONE),
    };
    let shape = match form {
        Form::Plain => target.shape("Members", quote!(const { &[#(#names),*] }, #other)),
        Form::Tagged | Form::Adjacent => {
            let tag = target.attrs.tag();
            let content = target.attrs.content().map_or(String::new(), LitStr::value);
            let json = match (&target.attrs.serde_tag, &target.attrs.serde_content) {
                (None, _) => quote!(External),
                (Some(_), None) => quote!(Internal),
                (Some(_), Some(_)) => quote!(Adjacent),
            };
            let closed = target.attrs.closed;
            target.shape(
                "Union",
                quote! {
                    const {
                        &#lib::Union {
                            tag: #tag,
                            content: #content,
                            names: &[#(#names),*],
                            variants: const { &[#(#held),*] },
                            form: #lib::Form::#json,
                            other: #other,
                            closed: #closed,
                        }
                    }
                },
            )
        }
        Form::Untagged => target.shape("OneOf", quote!(const { &[#(#held),*] })),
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
            Content::Tuple(types) => (
                quote!(Self::#ident(#(<#types as #lib::Typed>::blank()),*)),
                quote!(&[#(<#types as #lib::Typed>::BLANK_DEPTH),*]),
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
            (Content::Newtype(ty), Form::Adjacent) => {
                quote!(Self::#ident(#lib::Held::<#ty>::read(reader)))
            }
            (Content::Tuple(types), _) => {
                let places = (0..types.len()).map(Literal::usize_unsuffixed);
                quote! {{
                    let value = #lib::Held::<(#(#types),*)>::read(reader);
                    Self::#ident(#(value.#places),*)
                }}
            }
            (Content::Record(record), Form::Adjacent) => record.take(quote!(Self::#ident), true),
            (Content::Newtype(ty), Form::Tagged) => {
                quote!(Self::#ident(#lib::variant::<#ty>(reader)))
            }
            (Content::Newtype(ty), _) => quote!(Self::#ident(<#ty as #lib::Typed>::take(reader))),
            (Content::Record(record), _) => record.take(quote!(Self::#ident), false),
        };
        (pattern, take)
    });
    let takes: Vec<_> = takes.collect();
    // A variant that holds a struct can be several hundred bytes. In a list it is read where it
    // stays, or it would be moved twice.
    let push = (*form == Form::Tagged).then(|| {
        let arms = variants.iter().zip(&takes).map(|(variant, (pattern, take))| {
            let ident = &variant.ident;
            let place = match &variant.content {
                Content::Newtype(ty) => Some(quote! {
                    #pattern if <#ty as #lib::Typed>::NEEDS_BLANK => {
                        list.push(Self::#ident(<#ty as #lib::Typed>::blank()));
                        if let ::core::option::Option::Some(Self::#ident(value)) = list.last_mut() {
                            #lib::Typed::read(value, reader);
                        }
                    }
                }),
                _ => None,
            };
            quote!(#place #pattern => list.push(#take),)
        });
        quote! {
            fn push(list: &mut ::std::vec::Vec<Self>, reader: &mut #lib::Reader<'_>) {
                const { ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0) };
                match reader.variant(#count) {
                    #(#arms)*
                }
            }
        }
    });
    let takes = takes
        .iter()
        .map(|(pattern, take)| quote!(#pattern => #take,));

    let views = variants.iter().enumerate().map(|(at, variant)| {
        let (at, ident) = (Literal::usize_unsuffixed(at), &variant.ident);
        match (&variant.content, form) {
            (_, Form::Untagged) => quote!(Self::#ident { .. } => #lib::Ref::OneOf(#at, self),),
            (Content::Unit, Form::Plain) => quote!(Self::#ident => #lib::Ref::Member(#at),),
            (Content::Unit, _) => {
                quote!(Self::#ident => #lib::Ref::Union(#at, &#lib::Unit),)
            }
            (_, Form::Adjacent) => quote!(Self::#ident { .. } => #lib::Ref::Union(#at, self),),
            (Content::Newtype(_), _) => quote! {
                Self::#ident(value) => #lib::Ref::Union(#at, #lib::Fields::as_struct(value)),
            },
            (Content::Record(_) | Content::Tuple(_), _) => {
                quote!(Self::#ident { .. } => #lib::Ref::Union(#at, self),)
            }
        }
    });

    let identity = target.identity();
    let encode = target.implement(
        "Encode",
        quote! {
            const CLASS: #lib::Class = #lib::Class::#class;
            type Identity = #identity;

            #shape
            fn view(&self) -> #lib::Ref<'_> {
                const { #asserts };
                match self {
                    #(#views)*
                    #(Self::#skipped { .. } => #lib::Ref::Unfit,)*
                }
            }
        },
    );
    let typed = target.implement_read(
        "Typed",
        quote! {
            const BLANK_DEPTH: usize = {
                #asserts
                #lib::deeper(#depths)
            };

            fn blank() -> Self {
                const { ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0) };
                #blank_value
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
            #push
        },
    );

    let items = (*form == Form::Untagged).then(|| {
        let arms = variants.iter().map(|variant| {
            let ident = &variant.ident;
            match &variant.content {
                Content::Newtype(_) => quote!(Self::#ident(value) => #lib::Encode::view(value),),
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
    // With `content` the fields of a variant are a struct of their own, inside the one of the enum.
    let (outer, lent) = match form {
        Form::Adjacent => content(target, variants),
        _ => (None, Vec::new()),
    };
    let own = match form {
        Form::Adjacent => "Below",
        _ => "Struct",
    };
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
            own,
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
    let via = (!converted.is_empty() || !lent.is_empty()).then(|| {
        target.implement(
            "Via",
            quote! {
                fn with(&self, number: usize, visit: &mut dyn ::core::ops::FnMut(#lib::Ref<'_>)) {
                    match self {
                        #(#lent)*
                        #(#converted)*
                        #[allow(unreachable_patterns)]
                        _ => {}
                    }
                }
            },
        )
    });
    quote!(#encode #typed #items #outer #shown #via)
}

/// Shows the variants of an enum with `content`. Each is a struct of one field, whose value is the
/// field of the variant, the list of its fields or the struct of its fields. The last two exist
/// only while they are written; the second result are the arms that make them.
fn content(target: &Target, variants: &[Variant]) -> (Option<TokenStream>, Vec<TokenStream>) {
    let lib = &target.lib;
    let (mut tables, mut views, mut lent) = (Vec::new(), Vec::new(), Vec::new());
    for (at, variant) in variants.iter().enumerate() {
        let ident = &variant.ident;
        let number = Literal::usize_unsuffixed(at * VARIANT + CONTENT);
        match &variant.content {
            Content::Unit => continue,
            Content::Newtype(ty) => {
                tables.push(quote!(Self::#ident { .. } => #lib::Held::<#ty>::TABLE,));
                views.push(quote!(Self::#ident(value) => #lib::Encode::view_field(value),));
                continue;
            }
            Content::Tuple(types) => {
                let names: Vec<_> = (0..types.len())
                    .map(|at| format_ident!("__field{at}"))
                    .collect();
                lent.push(quote! {
                    Self::#ident(#(#names),*) if number == #number => {
                        visit(#lib::Ref::Fixed(&#lib::List([#(#lib::Encode::view(#names)),*])));
                    }
                });
            }
            Content::Record(_) => lent.push(quote! {
                Self::#ident { .. } if number == #number => {
                    visit(#lib::Ref::Struct(&#lib::Inside(self)));
                }
            }),
        }
        tables.push(quote!(Self::#ident { .. } => #lib::Table::ONE,));
        views.push(quote!(Self::#ident { .. } => #lib::Ref::Via(self, #number),));
    }
    let shown = (!tables.is_empty()).then(|| {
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
                fn at(&self, _: usize) -> #lib::Ref<'_> {
                    match self {
                        #(#views)*
                        #[allow(unreachable_patterns)]
                        _ => #lib::Ref::Absent,
                    }
                }
            },
        )
    });
    (shown, lent)
}

/// What a variant holds, as data.
fn held(target: &Target, form: &Form, variant: &Variant) -> TokenStream {
    let lib = &target.lib;
    match &variant.content {
        Content::Unit => quote!(#lib::Variant::Unit),
        Content::Newtype(ty) => {
            quote!(#lib::Variant::One(#lib::asked::<#ty, __HyperflyUse>()))
        }
        Content::Tuple(types) => {
            let get = target.get(&quote!((#(#types),*)));
            quote!(#lib::Variant::One(#get))
        }
        Content::Record(record) => {
            let rules = record.rules(target.attrs.closed, *form != Form::Untagged);
            let data = record.data(rules);
            quote!(#lib::Variant::Record(#data))
        }
    }
}

/// What only the compiler can check, because it depends on other types.
fn asserts(target: &Target, form: &Form, variants: &[Variant]) -> TokenStream {
    let lib = &target.lib;
    match form {
        Form::Plain | Form::Adjacent => TokenStream::new(),
        Form::Tagged => {
            let tag = target.attrs.tag();
            let structs = variants.iter().flat_map(|variant| match &variant.content {
                Content::Unit | Content::Tuple(_) => Vec::new(),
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
                Content::Newtype(ty) => quote!(<#ty as #lib::Encode>::CLASS),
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
