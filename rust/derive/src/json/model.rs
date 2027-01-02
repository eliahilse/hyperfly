//! A type with the names and rules that its attributes give it.

use std::collections::HashSet;

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, ToTokens};
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Generics, Ident, Index, LitStr, Member, Result, Type, Visibility};

use super::attr::{self, refuse, Source, Way};
use crate::attrs::Rule;
use crate::record::option;

pub struct Model {
    pub ident: Ident,
    pub vis: Visibility,
    pub generics: Generics,
    pub attrs: attr::Container,
    pub body: Body,
}

pub enum Body {
    Struct(Fields),
    Enum(Vec<Variant>),
}

pub struct Variant {
    pub ident: Ident,
    pub name: String,
    pub attrs: attr::Variant,
    pub fields: Fields,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Unit,
    Single,
    Tuple,
    Named,
}

pub struct Fields {
    pub kind: Kind,
    pub all: Vec<Field>,
}

pub struct Field {
    pub member: Member,
    /// The variable that holds the value, or a reference to it.
    pub local: Ident,
    pub ty: Type,
    pub name: String,
    pub attrs: attr::Field,
    pub span: Span,
}

/// How a choice says which variant it is.
pub enum Tagging {
    /// `{"name": value}`, or the name alone.
    Outside,
    /// A field of the variant's own record.
    Inside(String),
    /// A field beside the one with the value.
    Beside(String, String),
    /// Not at all: the first variant that fits.
    Nowhere,
}

impl Model {
    pub fn read(input: DeriveInput, way: Way) -> Result<Self> {
        let attrs = attr::Container::read(&input.attrs, way)?;
        let span = input.ident.span();
        let body = match input.data {
            Data::Struct(data) => {
                let tagged = attrs.tag.is_some() || attrs.content.is_some() || attrs.untagged;
                if tagged || attrs.rename_all_fields.is_some() {
                    return refuse(span, "`tag`, `content` and `untagged` are for enums");
                }
                let fields = Fields::read(data.fields, &attrs, attrs.rename_all, way)?;
                if attrs.transparent
                    && fields
                        .all
                        .iter()
                        .filter(|field| !field.is_skipped())
                        .count()
                        != 1
                {
                    return refuse(span, "`transparent` needs one field and no other");
                }
                if fields.kind == Kind::Single && !attrs.transparent {
                    let field = &fields.all[0];
                    if field.attrs.skip_reading || field.attrs.skip_writing {
                        return refuse(field.span, "the only value cannot be skipped");
                    }
                }
                Body::Struct(fields)
            }
            Data::Enum(data) => {
                if attrs.default.is_some() || attrs.transparent {
                    return refuse(span, "`default` and `transparent` are for structs");
                }
                let variants = data.variants.into_iter().map(|variant| {
                    let of_it = attr::Variant::read(&variant.attrs, way)?;
                    let rule = of_it.rename_all.or(attrs.rename_all_fields);
                    let fields = Fields::read(variant.fields, &attrs, rule, way)?;
                    if of_it.other && fields.kind != Kind::Unit {
                        return refuse(
                            variant.ident.span(),
                            "`other` is for variants without a value",
                        );
                    }
                    Ok(Variant {
                        name: attr::name(of_it.rename.as_ref(), &variant.ident, |own| {
                            attrs
                                .rename_all
                                .map_or(own.to_owned(), |case| case.variant(own))
                        }),
                        fields,
                        ident: variant.ident,
                        attrs: of_it,
                    })
                });
                let variants = variants.collect::<Result<Vec<_>>>()?;
                refuse_clashes(&variants, &attrs, way)?;
                if attrs.identifier && variants.iter().any(|one| one.fields.kind != Kind::Unit) {
                    return refuse(span, "`variant_identifier` is for variants without a value");
                }
                Body::Enum(variants)
            }
            Data::Union(data) => return refuse(data.union_token.span, "a union has no JSON"),
        };
        Ok(Self {
            ident: input.ident,
            vis: input.vis,
            generics: input.generics,
            attrs,
            body,
        })
    }

    pub fn tagging(&self) -> Result<Tagging> {
        let attrs = &self.attrs;
        Ok(match (&attrs.tag, &attrs.content, attrs.untagged) {
            (None, None, false) => Tagging::Outside,
            (Some(tag), None, false) => Tagging::Inside(tag.value()),
            (Some(tag), Some(content), false) if tag.value() == content.value() => {
                return refuse(content.span(), "the tag has this name already");
            }
            (Some(tag), Some(content), false) => Tagging::Beside(tag.value(), content.value()),
            (None, None, true) => Tagging::Nowhere,
            _ => {
                return refuse(
                    self.ident.span(),
                    "`tag`, `content` and `untagged` do not fit",
                );
            }
        })
    }

    /// What a refusal calls the type.
    pub fn name(&self) -> &Ident {
        let last = self
            .attrs
            .remote
            .as_ref()
            .and_then(|path| path.segments.last());
        last.map_or(&self.ident, |last| &last.ident)
    }

    /// What the generated code calls the type.
    pub fn this(&self) -> TokenStream {
        match &self.attrs.remote {
            Some(path) => path.to_token_stream(),
            None => quote!(Self),
        }
    }

    /// The fields that go this way by the trait of their own type, and whether each of them stands in
    /// this one's record.
    fn by_trait(&self, way: Way) -> Vec<(&Field, bool)> {
        let tagged = self.attrs.tag.is_some() && self.attrs.content.is_none();
        let all: Vec<_> = match &self.body {
            Body::Struct(fields) => vec![(fields, false)],
            Body::Enum(variants) => {
                let skipped = |variant: &&Variant| match way {
                    Way::Write => variant.attrs.skip_writing,
                    Way::Read => variant.attrs.skip_reading,
                };
                let kept = variants.iter().filter(|one| !skipped(one));
                kept.map(|one| (&one.fields, tagged && one.fields.kind == Kind::Single))
                    .collect()
            }
        };
        let all = all.into_iter().flat_map(|(fields, whole)| {
            let all = fields.all.iter();
            all.map(move |field| (field, whole || field.attrs.flatten))
        });
        let own = |(field, _): &(&Field, bool)| match way {
            Way::Write => !field.attrs.skip_writing && field.attrs.write.is_none(),
            Way::Read => !field.attrs.skip_reading && field.attrs.read.is_none(),
        };
        all.filter(own).collect()
    }

    /// The fields that read as the default of their own type where the text does not have them.
    fn by_default(&self) -> Vec<&Field> {
        let all: Vec<_> = match &self.body {
            Body::Struct(fields) => vec![fields],
            Body::Enum(variants) => variants.iter().map(|one| &one.fields).collect(),
        };
        let all = all.into_iter().flat_map(|fields| &fields.all);
        let by_default = |field: &&Field| match field.attrs.default {
            Some(Source::Default) => true,
            Some(Source::Path(_)) => false,
            None => field.attrs.skip_reading && self.attrs.default.is_none(),
        };
        all.filter(by_default).collect()
    }

    /// `impl<...> Trait for Type<...> where ...`. `of` is asked of every type parameter that goes
    /// this way, and `flat` of the types whose fields stand in this one's record.
    pub fn header(
        &self,
        way: Way,
        of: &TokenStream,
        each: &TokenStream,
        flat: &TokenStream,
    ) -> TokenStream {
        let mut generics = self.generics.clone();
        let (by_trait, mut by_default) = (self.by_trait(way), self.by_default());
        if way == Way::Write {
            by_default.clear();
        }
        let mut parameters = Vec::new();
        for parameter in generics.type_params_mut() {
            let name = parameter.ident.clone();
            if by_trait.iter().any(|(field, _)| field.mentions(&name)) {
                parameter.bounds.push(syn::parse_quote!(#each));
            }
            if by_default.iter().any(|field| field.mentions(&name)) {
                let default = quote!(::core::default::Default);
                parameter.bounds.push(syn::parse_quote!(#default));
            }
            parameters.push(name);
        }
        if !parameters.is_empty() {
            let rules = &mut generics.make_where_clause().predicates;
            for (field, in_record) in by_trait {
                if !parameters.iter().any(|name| field.mentions(name)) {
                    continue;
                }
                let ty = &field.ty;
                if in_record {
                    rules.push(syn::parse_quote!(#ty: #flat));
                } else if way == Way::Write && !field.mentions(&self.ident) {
                    // a type in there may ask more of the parameter, such as fields of its own
                    rules.push(syn::parse_quote!(#ty: #each));
                }
            }
            if way == Way::Read && matches!(self.attrs.default, Some(Source::Default)) {
                rules.push(syn::parse_quote!(Self: ::core::default::Default));
            }
        }
        let (before, _, rules) = generics.split_for_impl();
        let (_, arguments, _) = self.generics.split_for_impl();
        let ident = &self.ident;
        quote!(impl #before #of for #ident #arguments #rules)
    }
}

impl Fields {
    fn read(
        fields: syn::Fields,
        container: &attr::Container,
        rule: Option<Rule>,
        way: Way,
    ) -> Result<Self> {
        let kind = match &fields {
            syn::Fields::Unit => Kind::Unit,
            syn::Fields::Named(_) => Kind::Named,
            syn::Fields::Unnamed(fields) if fields.unnamed.len() == 1 => Kind::Single,
            syn::Fields::Unnamed(_) => Kind::Tuple,
        };
        let all = fields.into_iter().enumerate().map(|(at, field)| {
            let attrs = attr::Field::read(&field.attrs, way)?;
            // the place of the type with the names of the derive, for a type that a macro makes
            let span = Span::call_site().located_at(field.ty.span());
            let named = attrs.rename.is_some() || !attrs.aliases.is_empty() || attrs.flatten;
            if kind != Kind::Named && (named || attrs.omit.is_some()) {
                return refuse(
                    span,
                    "a field without a name has none to change or leave out",
                );
            }
            if attrs.flatten && (!attrs.aliases.is_empty() || attrs.omit.is_some()) {
                return refuse(span, "a flattened field has no name and is never left out");
            }
            if attrs.flatten && attrs.function(way).is_some() {
                return refuse(span, FLAT_FUNCTION);
            }
            refuse_words(&attrs, container, kind, &field.ty, span)?;
            Ok(Field {
                name: match &field.ident {
                    Some(own) => attr::name(attrs.rename.as_ref(), own, |own| {
                        rule.map_or(own.to_owned(), |case| case.field(own))
                    }),
                    None => at.to_string(),
                },
                member: match field.ident {
                    Some(own) => Member::Named(own),
                    None => Member::Unnamed(Index::from(at)),
                },
                local: format_ident!("__{at}"),
                ty: field.ty,
                attrs,
                span,
            })
        });
        let all = Self {
            kind,
            all: all.collect::<Result<_>>()?,
        };
        let mut taken = HashSet::new();
        for field in all.by_name().filter(|_| way == Way::Read) {
            for name in names(&field.name, &field.attrs.aliases) {
                if !taken.insert(name) {
                    return refuse(field.span, "another field reads under this name");
                }
            }
        }
        Ok(all)
    }

    /// A value that is skipped leaves nothing.
    pub fn kind_read(&self) -> Kind {
        match self.all.first() {
            Some(field) if self.kind == Kind::Single && field.attrs.skip_reading => Kind::Unit,
            _ => self.kind,
        }
    }

    pub fn kind_written(&self) -> Kind {
        match self.all.first() {
            Some(field) if self.kind == Kind::Single && field.attrs.skip_writing => Kind::Unit,
            _ => self.kind,
        }
    }

    /// `{ name: __0, other: __1 }` for a pattern that borrows, or to make the value.
    pub fn braces(&self) -> TokenStream {
        let parts = self.all.iter().map(|field| {
            let (member, local) = (&field.member, &field.local);
            quote!(#member: #local)
        });
        quote!({ #(#parts),* })
    }

    pub fn written(&self) -> impl Iterator<Item = &Field> {
        self.all.iter().filter(|field| !field.attrs.skip_writing)
    }

    /// The fields that are read under their own names.
    pub fn by_name(&self) -> impl Iterator<Item = &Field> {
        self.all
            .iter()
            .filter(|field| !field.attrs.skip_reading && !field.attrs.flatten)
    }

    pub fn flattened(&self) -> impl Iterator<Item = &Field> {
        self.all
            .iter()
            .filter(|field| !field.attrs.skip_reading && field.attrs.flatten)
    }
}

impl Field {
    pub fn is_skipped(&self) -> bool {
        self.attrs.skip_reading && self.attrs.skip_writing
    }

    /// Whether the type of the field names `parameter`.
    fn mentions(&self, parameter: &Ident) -> bool {
        if let Type::Path(path) = &self.ty {
            let last = path.path.segments.last();
            if last.is_some_and(|last| last.ident == "PhantomData") {
                return false;
            }
        }
        fn within(tokens: TokenStream, name: &str) -> bool {
            tokens.into_iter().any(|token| match token {
                proc_macro2::TokenTree::Ident(ident) => ident == name,
                proc_macro2::TokenTree::Group(group) => within(group.stream(), name),
                _ => false,
            })
        }
        within(self.ty.to_token_stream(), &parameter.to_string())
    }

    /// The value of a field the text does not have, if the attributes name one.
    pub fn instead(&self, container: &attr::Container) -> Option<TokenStream> {
        match (&self.attrs.default, &container.default) {
            (Some(Source::Path(path)), _) => Some(quote!(#path())),
            (Some(Source::Default), _) => Some(quote!(::core::default::Default::default())),
            (None, Some(_)) => {
                let member = self.member.to_token_stream();
                Some(quote!(__base.#member))
            }
            (None, None) => None,
        }
    }
}

/// Whether `or_missing`, `keep_null` and `required` have a meaning where they stand.
fn refuse_words(
    attrs: &attr::Field,
    container: &attr::Container,
    kind: Kind,
    ty: &Type,
    span: Span,
) -> Result<()> {
    let (or_missing, keep_null, required) = (attrs.or_missing, attrs.keep_null, attrs.required);
    if !(or_missing || keep_null || required) {
        return Ok(());
    }
    let default = attrs.default.is_some() || container.default.is_some();
    let why = if kind != Kind::Named || attrs.flatten {
        "`or_missing`, `keep_null` and `required` are for a field that stands under its own name"
    } else if attrs.skip_reading {
        "`or_missing`, `keep_null` and `required` are for a field that is read"
    } else if attrs.read.is_some() {
        "`or_missing`, `keep_null` and `required` read the field, so no function can"
    } else if required && keep_null {
        "a field cannot be `required` and tell null from a missing field"
    } else if required && or_missing {
        "a field cannot be `required` and count as missing where it does not fit"
    } else if required && attrs.omit.is_some() {
        "the field is `required`, but `skip_serializing_if` leaves it out"
    } else if required && default {
        "the field is `required`, but there is a default for a text without it"
    } else if (required || keep_null) && option(ty).is_none() {
        "`keep_null` and `required` are for an `Option`"
    } else if or_missing && option(ty).is_none() && !default {
        "`or_missing` needs an `Option` or a `default`, for a value that does not fit"
    } else {
        return Ok(());
    };
    refuse(span, why)
}

/// Why a field whose own fields stand in the object around it cannot name a function.
pub const FLAT_FUNCTION: &str =
    "a function reads and writes whole values, and these fields stand in the object of another type";

/// serde refuses a field that is named like the tag beside it. Two variants that read under one
/// name would leave the second one out of reach.
fn refuse_clashes(variants: &[Variant], attrs: &attr::Container, way: Way) -> Result<()> {
    let mut taken = HashSet::new();
    let read = |variant: &&Variant| way == Way::Read && !variant.attrs.skip_reading;
    for variant in variants.iter().filter(read) {
        for name in names(&variant.name, &variant.attrs.aliases) {
            if !taken.insert(name) {
                return refuse(
                    variant.ident.span(),
                    "another variant reads under this name",
                );
            }
        }
    }
    let (Some(tag), None) = (&attrs.tag, &attrs.content) else {
        return Ok(());
    };
    let fields = variants.iter().flat_map(|variant| &variant.fields.all);
    for field in fields.filter(|field| !field.is_skipped() && !field.attrs.flatten) {
        if names(&field.name, &field.attrs.aliases).contains(&tag.value()) {
            return refuse(field.span, "the tag has this name already");
        }
    }
    Ok(())
}

/// Every name that reads as the same, in the order in which a refusal lists them.
pub fn names(own: &str, aliases: &[LitStr]) -> Vec<String> {
    let mut names: Vec<_> = aliases.iter().map(LitStr::value).collect();
    names.push(own.to_owned());
    names.sort();
    names.dedup();
    names
}

/// The name of a field as it stands in the text behind another field.
pub fn written_name(name: &str) -> String {
    format!(",\"{name}\":")
}
