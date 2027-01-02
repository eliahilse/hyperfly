//! What `ReadJson` derives: straight from the text, field by field.

use proc_macro2::{Literal, TokenStream};
use quote::{quote, quote_spanned};
use syn::{Ident, Result, Type};

use crate::record::option;

use super::attr::{refuse, Container, Source, Way};
use super::model::{
    names, written_name, Body, Field, Fields, Kind, Model, Tagging, Variant, FLAT_FUNCTION,
};

pub fn derive(model: &Model) -> Result<TokenStream> {
    let attrs = &model.attrs;
    if let Some(ty) = &attrs.from {
        let make = quote!(::core::convert::From::from);
        return Ok(through(model, ty, None, make));
    }
    if let Some(ty) = &attrs.try_from {
        let shape = quote!(<#ty as __json::ReadJson>::SHAPE);
        return Ok(whole(
            model,
            quote! {
                let __value = <#ty as __json::ReadJson>::read_json(__r)?;
                ::core::convert::TryFrom::try_from(__value).map_err(|__why| __r.refuse(__why))
            },
            quote! {
                const SHAPE: &'static __json::Shape = #shape;
                const BY_POSITION: bool = <#ty as __json::ReadJson>::BY_POSITION;

                fn absent() -> ::core::option::Option<Self> {
                    let __value = <#ty as __json::ReadJson>::absent()?;
                    ::core::result::Result::ok(::core::convert::TryFrom::try_from(__value))
                }

                fn read_fields(
                    __fields: &mut __json::Fields<'_, '_>,
                ) -> ::core::result::Result<Self, __json::Refused> {
                    let __value = <#ty as __json::ReadJson>::read_fields(__fields)?;
                    ::core::convert::TryFrom::try_from(__value)
                        .map_err(|__why| __fields.refuse(__why))
                }
            },
        ));
    }
    match &model.body {
        Body::Struct(fields) => Ok(of_struct(model, fields)),
        Body::Enum(variants) => of_enum(model, variants),
    }
}

/// The type reads its whole text itself. `more` are the other items of the trait.
fn whole(model: &Model, body: TokenStream, more: TokenStream) -> TokenStream {
    if model.attrs.remote.is_some() {
        let (ident, vis, this) = (&model.ident, &model.vis, model.this());
        return quote! {
            #[automatically_derived]
            impl #ident {
                #vis fn read_json(
                    __r: &mut __json::TextReader<'_>,
                ) -> ::core::result::Result<#this, __json::Refused> {
                    #body
                }
            }
        };
    }
    let of = quote!(__json::ReadJson);
    let header = model.header(Way::Read, &of, &of, &of);
    quote! {
        #[automatically_derived]
        #header {
            fn read_json(
                __r: &mut __json::TextReader<'_>,
            ) -> ::core::result::Result<Self, __json::Refused> {
                #body
            }

            #more
        }
    }
}

/// The type is read from fields, its own ones or those of a record around it.
fn record(model: &Model, shape: TokenStream, body: TokenStream) -> TokenStream {
    if model.attrs.remote.is_some() {
        let read = quote! {
            const __SHAPE: &__json::Shape = &#shape;
            __r.fields_of(__SHAPE, |__fields| { #body })
        };
        return whole(model, read, quote!());
    }
    whole(
        model,
        quote!(__json::read_record(__r)),
        quote! {
            const SHAPE: &'static __json::Shape = &#shape;
            const BY_POSITION: bool = true;

            fn read_fields(
                __fields: &mut __json::Fields<'_, '_>,
            ) -> ::core::result::Result<Self, __json::Refused> {
                #body
            }
        },
    )
}

/// The type is another one in the text, out of which `make` makes it.
fn through(model: &Model, ty: &Type, with: Option<TokenStream>, make: TokenStream) -> TokenStream {
    let of = quote!(<#ty as __json::ReadJson>);
    if let Some(path) = with {
        return whole(model, quote!(#path(__r).map(#make)), quote!());
    }
    whole(
        model,
        quote!(#of::read_json(__r).map(#make)),
        quote! {
            const SHAPE: &'static __json::Shape = #of::SHAPE;
            const BY_POSITION: bool = #of::BY_POSITION;

            fn absent() -> ::core::option::Option<Self> {
                #of::absent().map(#make)
            }

            fn read_fields(
                __fields: &mut __json::Fields<'_, '_>,
            ) -> ::core::result::Result<Self, __json::Refused> {
                #of::read_fields(__fields).map(#make)
            }
        },
    )
}

fn of_struct(model: &Model, fields: &Fields) -> TokenStream {
    let (ident, this) = (model.name(), model.this());
    if model.attrs.transparent {
        let others = fields.all.iter().filter(|field| field.is_skipped());
        let others = others.map(|field| {
            let (local, value) = (&field.local, skipped(field, &model.attrs));
            quote!(let #local = #value;)
        });
        let Some(only) = fields.all.iter().find(|field| !field.is_skipped()) else {
            return quote!();
        };
        let (local, braces) = (&only.local, fields.braces());
        let make = quote!(|#local| { #(#others)* #this #braces });
        let with = only.attrs.read.as_ref().map(|path| quote!(#path));
        return through(model, &only.ty, with, make);
    }
    match fields.kind {
        Kind::Named => {
            let shape = shape(fields, &model.attrs, format!("struct {ident}"));
            let known = match model.attrs.remote {
                Some(_) => quote!(__SHAPE),
                None => quote!(<Self as __json::ReadJson>::SHAPE),
            };
            record(model, shape, named(fields, &model.attrs, known, this))
        }
        Kind::Unit => {
            let read = quote!(__r.unit(true)?; ::core::result::Result::Ok(#this));
            whole(model, read, quote!())
        }
        Kind::Single => {
            let value = single(&fields.all[0]);
            let read = quote!(let __0 = #value; ::core::result::Result::Ok(#this { 0: __0 }));
            let ty = &fields.all[0].ty;
            let more =
                fields.all[0].attrs.read.is_none().then(
                    || quote!(const BY_POSITION: bool = <#ty as __json::ReadJson>::BY_POSITION;),
                );
            whole(model, read, quote!(#more))
        }
        Kind::Tuple => {
            let what = format!("struct {ident}");
            whole(model, tuple(fields, &model.attrs, what, this), quote!())
        }
    }
}

/// The value of the only field.
fn single(field: &Field) -> TokenStream {
    let ty = &field.ty;
    match &field.attrs.read {
        Some(path) => quote!(#path(__r)?),
        None => quote_spanned!(field.span=> <#ty as __json::ReadJson>::read_json(__r)?),
    }
}

/// What a field holds that the text never has.
fn skipped(field: &Field, container: &Container) -> TokenStream {
    let value = field.instead(container);
    value.unwrap_or_else(|| quote!(::core::default::Default::default()))
}

/// The record's own default, if a field takes its value from there.
fn base(fields: &Fields, container: &Container, this: &TokenStream) -> TokenStream {
    let asked = fields
        .all
        .iter()
        .any(|field| field.attrs.default.is_none() && !field.attrs.flatten);
    match &container.default {
        Some(source) if asked => {
            let value = match source {
                Source::Default => quote!(::core::default::Default::default()),
                Source::Path(path) => quote!(#path()),
            };
            quote!(let __base: #this = #value;)
        }
        _ => quote!(),
    }
}

fn shape(fields: &Fields, container: &Container, what: String) -> TokenStream {
    let listed = fields
        .by_name()
        .flat_map(|field| names(&field.name, &field.attrs.aliases));
    let listed = listed.map(|name| written_name(&name));
    let (closed, flattens) = (container.closed, fields.flattened().next().is_some());
    let aliases = if fields
        .by_name()
        .any(|field| !field.attrs.aliases.is_empty())
    {
        let owners = fields.by_name().enumerate();
        let owners =
            owners.flat_map(|(at, field)| vec![at; names(&field.name, &field.attrs.aliases).len()]);
        let own = fields.by_name().map(|field| written_name(&field.name));
        quote!(::core::option::Option::Some((&[#(#owners),*], &[#(#own),*])))
    } else {
        quote!(::core::option::Option::None)
    };
    quote! {
        __json::Shape {
            what: #what,
            names: &[#(#listed),*],
            aliases: #aliases,
            closed: #closed,
            flattens: #flattens,
        }
    }
}

fn named(
    fields: &Fields,
    container: &Container,
    shape: TokenStream,
    make: TokenStream,
) -> TokenStream {
    let slots = fields.by_name().map(|field| {
        let (local, ty) = (&field.local, &field.ty);
        // whether it was there, and what of it fits
        let ty = match field.attrs.or_missing {
            true => quote!(::core::option::Option<#ty>),
            false => quote!(#ty),
        };
        quote!(let mut #local: ::core::option::Option<#ty> = ::core::option::Option::None;)
    });
    let arms = fields.by_name().enumerate().map(|(at, field)| {
        let (local, ty) = (&field.local, &field.ty);
        let inner = option(ty).filter(|_| field.attrs.keep_null);
        let read = match (&field.attrs.read, inner) {
            (Some(path), _) => quote!(#path),
            (None, Some(inner)) => quote_spanned! {field.span=>
                |__r| <#inner as __json::ReadJson>::read_json(__r).map(::core::option::Option::Some)
            },
            (None, None) => quote_spanned!(field.span=> <#ty as __json::ReadJson>::read_json),
        };
        if field.attrs.or_missing {
            return quote_spanned! {field.span=> #at => {
                let __by_position = <#ty as __json::ReadJson>::BY_POSITION;
                __fields.take_fitting(&mut #local, __by_position, #read)
            }};
        }
        match field.attrs.read.is_some() || inner.is_some() {
            true => quote!(#at => __fields.take_with(&mut #local, #read),),
            false => quote_spanned!(field.span=> #at => __fields.take(&mut #local),),
        }
    });
    let flattened: Vec<_> = fields.flattened().map(flattened).collect();
    let (rest, next) = match flattened.is_empty() {
        true => (quote!(), quote!(next(#shape))),
        false => (
            quote!(let mut __rest = __json::Rest::default();),
            quote!(next_or_keep(#shape, &mut __rest)),
        ),
    };
    let end = match container.closed && !flattened.is_empty() {
        true => quote!(__fields.end(&__rest)?;),
        false => quote!(),
    };
    let base = base(fields, container, &make_type(&make, container));
    let values = values(fields, container);
    let braces = fields.braces();
    quote! {
        #(#slots)*
        #rest
        while let ::core::option::Option::Some(__at) = __fields.#next? {
            let __taken: ::core::result::Result<(), __json::Refused> = match __at {
                #(#arms)*
                _ => ::core::result::Result::Ok(()),
            };
            __taken?;
        }
        #base
        #values
        #(#flattened)*
        #end
        ::core::result::Result::Ok(#make #braces)
    }
}

/// The type whose default the record takes; only structs have one, so what makes them names it.
fn make_type(make: &TokenStream, container: &Container) -> TokenStream {
    match container.default {
        Some(_) => make.clone(),
        None => quote!(),
    }
}

/// A field that is read from what the other ones have left.
fn flattened(field: &Field) -> TokenStream {
    let (local, ty, check) = (&field.local, &field.ty, has_fields(field));
    quote_spanned!(field.span=> #check let #local: #ty = __fields.kept(&__rest)?;)
}

/// Stops the build where a type without fields stands for some.
fn has_fields(field: &Field) -> TokenStream {
    let ty = &field.ty;
    quote_spanned!(field.span=> const { <#ty as __json::ReadJson>::SHAPE.must_have_fields() })
}

/// Each field out of its slot, or what stands in for it.
fn values(fields: &Fields, container: &Container) -> TokenStream {
    let mut at = 0_usize;
    let all = fields
        .all
        .iter()
        .filter(|field| field.attrs.skip_reading || !field.attrs.flatten);
    let values = all.map(|field| {
        let local = &field.local;
        if field.attrs.skip_reading {
            let value = skipped(field, container);
            return quote!(let #local = #value;);
        }
        let here = at;
        at += 1;
        let fitting = field
            .attrs
            .or_missing
            .then(|| quote!(let #local = ::core::option::Option::flatten(#local);));
        let value = match field.instead(container) {
            Some(value) => quote! {
                let #local = match #local {
                    ::core::option::Option::Some(__value) => __value,
                    ::core::option::Option::None => #value,
                };
            },
            None if field.attrs.read.is_some() || field.attrs.required => {
                quote!(let #local = __fields.need_written(#local, #here)?;)
            }
            None => quote!(let #local = __fields.need(#local, #here)?;),
        };
        quote!(#fitting #value)
    });
    quote!(#(#values)*)
}

fn tuple(fields: &Fields, container: &Container, what: String, make: TokenStream) -> TokenStream {
    let shape = list_shape(fields, what);
    let read = named(fields, container, quote!(__SHAPE), make);
    quote! {
        const __SHAPE: &__json::Shape = #shape;
        __r.tuple(__SHAPE, |__fields| { #read })
    }
}

/// A list of values has no names, only their number.
fn list_shape(fields: &Fields, what: String) -> TokenStream {
    let count = fields.by_name().count();
    quote! {
        &__json::Shape {
            what: #what,
            names: &[""; #count],
            aliases: ::core::option::Option::None,
            closed: true,
            flattens: false,
        }
    }
}

fn of_enum(model: &Model, variants: &[Variant]) -> Result<TokenStream> {
    // whoever asks for the name of a variant alone may ask for any
    let read: Vec<_> = variants
        .iter()
        .filter(|variant| model.attrs.identifier || !variant.attrs.skip_reading)
        .collect();
    let of = Of {
        container: &model.attrs,
        ident: model.name(),
        this: model.this(),
    };
    let choice = choice(&read)?;
    if model.attrs.identifier {
        let arms = numbered(read.iter().map(|variant| of.make(variant)));
        let read = quote!(::core::result::Result::Ok(match __r.word(&#choice)? { #arms }));
        return Ok(whole(model, read, quote!()));
    }
    Ok(match model.tagging()? {
        Tagging::Outside => {
            let arms = read.iter().map(|variant| of.outside(variant));
            let arms = numbered(arms);
            let read = quote! {
                let (__at, __keyed) = __r.variant(&#choice)?;
                let __value = match __at { #arms };
                __r.end_variant(__keyed)?;
                ::core::result::Result::Ok(__value)
            };
            whole(model, read, quote!())
        }
        Tagging::Inside(tag) => {
            let arms = read.iter().map(|variant| of.inside(variant));
            let arms = numbered(arms.collect::<Result<Vec<_>>>()?);
            let what = format!("enum {}", of.ident);
            let shape = quote! {
                __json::Shape {
                    what: #what,
                    names: &[],
                    aliases: ::core::option::Option::None,
                    closed: false,
                    flattens: false,
                }
            };
            let read = quote!(match __fields.tag(#tag, &#choice)? { #arms });
            record(model, shape, read)
        }
        Tagging::Beside(tag, content) => {
            let arms = numbered(read.iter().map(|variant| of.beside(variant, &content)));
            let what = format!("enum {}", of.ident);
            let closed = of.container.closed;
            let read = quote! {
                __r.adjacent(
                    &__json::Adjacent {
                        what: #what,
                        tag: #tag,
                        content: #content,
                        choice: #choice,
                        closed: #closed,
                    },
                    |__r, __at, __lacks| match __at { #arms },
                )
            };
            whole(
                model,
                read,
                quote!(
                    const BY_POSITION: bool = true;
                ),
            )
        }
        Tagging::Nowhere => {
            let attempts = read.iter().map(|variant| of.content(variant));
            let read = quote! {
                #(
                    if let ::core::option::Option::Some(__value) =
                        __r.attempt_variant(|__r| { #attempts })
                    {
                        return ::core::result::Result::Ok(__value);
                    }
                )*
                ::core::result::Result::Err(__r.no_match())
            };
            whole(model, read, quote!())
        }
    })
}

/// Arms that make the variant at each place.
fn numbered(arms: impl IntoIterator<Item = TokenStream>) -> TokenStream {
    let arms = arms.into_iter().enumerate().map(|(at, arm)| {
        let at = Literal::usize_unsuffixed(at);
        quote!(#at => { #arm })
    });
    quote!(#(#arms)* _ => ::core::unreachable!())
}

fn choice(read: &[&Variant]) -> Result<TokenStream> {
    let of = |variant: &&Variant| names(&variant.name, &variant.attrs.aliases);
    let listed = read.iter().flat_map(of);
    let owners: Vec<_> = match read.iter().any(|variant| !variant.attrs.aliases.is_empty()) {
        true => read
            .iter()
            .enumerate()
            .flat_map(|(at, variant)| vec![at; of(variant).len()])
            .collect(),
        false => Vec::new(),
    };
    let mut others = read
        .iter()
        .enumerate()
        .filter(|(_, variant)| variant.attrs.other);
    let other = match (others.next(), others.next()) {
        (_, Some((_, more))) => return refuse(more.ident.span(), "one variant is `other` already"),
        (Some((at, _)), None) => quote!(::core::option::Option::Some(#at)),
        (None, None) => quote!(::core::option::Option::None),
    };
    Ok(quote! {
        __json::Choice {
            names: &[#(#listed),*],
            owners: &[#(#owners),*],
            other: #other,
        }
    })
}

/// What the variants have in common.
struct Of<'a> {
    container: &'a Container,
    ident: &'a Ident,
    this: TokenStream,
}

impl Of<'_> {
    fn what(&self, variant: &Variant) -> String {
        format!("{}::{}", self.ident, variant.ident)
    }

    fn make(&self, variant: &Variant) -> TokenStream {
        let (this, own) = (&self.this, &variant.ident);
        quote!(#this::#own)
    }

    /// The value behind the name of the variant.
    fn outside(&self, variant: &Variant) -> TokenStream {
        let make = self.make(variant);
        let fields = &variant.fields;
        let (tuple, shape) = match fields.kind {
            Kind::Unit => return quote!(__r.unit_variant(__keyed)?; #make),
            Kind::Single if fields.kind_read() == Kind::Unit => {
                let value = skipped(&fields.all[0], self.container);
                return quote!(__r.unit_variant(__keyed)?; #make(#value));
            }
            Kind::Single => {
                let value = single(&fields.all[0]);
                return quote!(__r.needs_value(__keyed)?; #make(#value));
            }
            Kind::Tuple => (true, list_shape(fields, self.what(variant))),
            Kind::Named => {
                let what = self.what(variant);
                let shape = shape(fields, self.container, what);
                (false, quote!(&#shape))
            }
        };
        let read = named(fields, self.container, quote!(__SHAPE), make);
        quote! {
            const __SHAPE: &__json::Shape = #shape;
            __r.variant_fields(__keyed, #tuple, __SHAPE, |__fields| { #read })?
        }
    }

    /// The fields of the variant beside its tag.
    fn inside(&self, variant: &Variant) -> Result<TokenStream> {
        let make = self.make(variant);
        let fields = &variant.fields;
        Ok(match fields.kind {
            Kind::Unit => quote! {
                __fields.finish()?;
                ::core::result::Result::Ok(#make)
            },
            Kind::Single if fields.kind_read() == Kind::Unit => {
                let value = skipped(&fields.all[0], self.container);
                quote! {
                    __fields.finish()?;
                    ::core::result::Result::Ok(#make(#value))
                }
            }
            Kind::Named => {
                let shape = shape(fields, self.container, self.what(variant));
                let read = named(fields, self.container, quote!(__SHAPE), make);
                quote! {
                    const __SHAPE: &__json::Shape = &#shape;
                    __json::apart(__fields, |__fields| { #read })
                }
            }
            Kind::Single => {
                let only = &fields.all[0];
                if only.attrs.read.is_some() {
                    return refuse(only.span, FLAT_FUNCTION);
                }
                let (ty, check) = (&only.ty, has_fields(only));
                quote_spanned! {only.span=>
                    #check
                    <#ty as __json::ReadJson>::read_fields(__fields).map(#make)
                }
            }
            Kind::Tuple => {
                return refuse(variant.ident.span(), "a list has no place for the tag");
            }
        })
    }

    /// The value of the variant, which stands next unless the object that begins at `__lacks` has none.
    fn beside(&self, variant: &Variant, name: &str) -> TokenStream {
        let make = self.make(variant);
        let missing = quote!(__r.missing(__begin, #name));
        let missing = match (variant.fields.kind, variant.fields.all.first()) {
            (Kind::Unit, _) => quote!(::core::result::Result::Ok(#make)),
            // a type that only a function reads may be no `ReadJson`
            (Kind::Single, Some(only)) if only.attrs.read.is_some() => {
                let ty = &only.ty;
                quote! {{
                    use __json::NoReader as _;
                    __json::Absent::<#ty>::NEW.value().map(#make).ok_or_else(|| #missing)
                }}
            }
            (Kind::Single, Some(only)) => {
                let ty = &only.ty;
                quote! {
                    <#ty as __json::ReadJson>::absent().map(#make).ok_or_else(|| #missing)
                }
            }
            _ => quote!(::core::result::Result::Err(#missing)),
        };
        let begin = match variant.fields.kind {
            Kind::Unit => quote!(_),
            _ => quote!(__begin),
        };
        let content = self.content(variant);
        quote! {
            match __lacks {
                ::core::option::Option::None => { #content }
                ::core::option::Option::Some(#begin) => #missing,
            }
        }
    }

    /// The variant out of its value alone.
    fn content(&self, variant: &Variant) -> TokenStream {
        let make = self.make(variant);
        let fields = &variant.fields;
        match fields.kind {
            Kind::Single if fields.kind_read() == Kind::Unit => {
                let value = skipped(&fields.all[0], self.container);
                quote!(__r.bare_variant()?; ::core::result::Result::Ok(#make(#value)))
            }
            Kind::Unit => {
                quote!(__r.bare_variant()?; ::core::result::Result::Ok(#make))
            }
            Kind::Single => {
                let value = single(&fields.all[0]);
                quote!(::core::result::Result::Ok(#make(#value)))
            }
            Kind::Tuple => {
                let what = self.what(variant);
                tuple(fields, self.container, what, make)
            }
            Kind::Named => {
                let shape = shape(fields, self.container, self.what(variant));
                let read = named(fields, self.container, quote!(__SHAPE), make);
                quote! {
                    const __SHAPE: &__json::Shape = &#shape;
                    __r.record_of(__SHAPE, |__fields| { #read })
                }
            }
        }
    }
}
