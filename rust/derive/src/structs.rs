//! `#[derive(Typed)]` on a struct.

use crate::attrs::{Attrs, Fallback, Place};
use crate::record::{Access, Record};
use crate::Target;
use proc_macro2::TokenStream;
use quote::{quote, ToTokens};
use syn::ext::IdentExt;
use syn::{DataStruct, Error, Fields, Index, Member, Result, Type};

pub fn expand(target: &Target, data: DataStruct) -> Result<TokenStream> {
    let attrs = &target.attrs;
    let plain = matches!(data.fields, Fields::Named(_)) && !attrs.transparent;
    if attrs.tag.is_some() {
        return Err(Error::new_spanned(
            &attrs.tag,
            "a struct with a tag has a constant field, which hyperfly does not write; use an enum of one variant",
        ));
    }
    let place = match plain {
        true => Place::Struct,
        false => Place::Wrapper,
    };
    attrs.check_place(place, &format!("the struct `{}`", target.ident))?;
    match &data.fields {
        Fields::Named(fields) if plain => {
            let record = Record::new(target, &fields.named, attrs.rename_all, attrs)?;
            Ok(named(target, &record))
        }
        Fields::Unit => Err(Error::new_spanned(
            &target.ident,
            "a struct without fields is null in JSON; there is nothing to send",
        )),
        fields => wrapper(target, fields),
    }
}

fn named(target: &Target, record: &Record) -> TokenStream {
    let lib = &target.lib;
    let name = target.ident.unraw().to_string();
    let base = target
        .attrs
        .fallback
        .as_ref()
        .map(|fallback| match fallback {
            Fallback::Default => quote!(<Self as ::core::default::Default>::default()),
            Fallback::Path(path) => quote!(#path()),
        });
    let blank = record.build_blank(quote!(Self), base);
    let depths = record.depths();
    let walk = record.walk(
        quote!(<Self as #lib::Fields>::TABLE),
        quote!(#lib::ReadFields::read_at(self, index, reader)),
    );
    let identity = target.identity();
    let encode = target.implement(
        "Encode",
        quote! {
            const CLASS: #lib::Class = #lib::Class::Object;
            type Identity = #identity;

            fn node(shapes: &mut #lib::Shapes) -> #lib::Node {
                shapes.named::<Self>(#name, |shapes| {
                    #lib::Node::Struct(<Self as #lib::Fields>::fields(shapes))
                })
            }
            fn view(&self) -> #lib::Ref<'_> {
                #lib::Ref::Struct(self)
            }
        },
    );
    let typed = target.implement_read(
        "Typed",
        quote! {
            const NEEDS_BLANK: bool = true;
            const BLANK_DEPTH: usize = #lib::deeper(#depths);

            fn blank() -> Self {
                const { ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0) };
                #blank
            }
            #[inline(never)]
            fn read(&mut self, reader: &mut #lib::Reader<'_>) {
                #walk
            }
        },
    );
    let (parts, count, table) = (record.parts(), record.count(), record.table());
    let (schema, read) = (record.schema(), record.read(Access::Own));
    let fields = target.implement(
        "Fields",
        quote! {
            const NAMES: &'static [&'static str] = &#lib::names::<#count>(#parts);
            const TABLE: &'static #lib::Table = #table;

            #[allow(unused_variables)]
            fn fields(shapes: &mut #lib::Shapes) -> ::std::vec::Vec<#lib::Field> {
                #schema
            }
            fn as_struct(&self) -> &dyn #lib::Struct {
                self
            }
        },
    );
    let read = target.implement_read(
        "ReadFields",
        quote! {
            #[allow(unused_variables)]
            fn read_at(&mut self, index: usize, reader: &mut #lib::Reader<'_>) {
                #read
            }
        },
    );
    let view = record.view(Access::Own, 0);
    let shown = target.implement(
        "Struct",
        quote! {
            fn table(&self) -> &'static #lib::Table {
                <Self as #lib::Fields>::TABLE
            }
            #[allow(unused_variables)]
            fn at(&self, index: usize) -> #lib::Ref<'_> {
                #view
            }
        },
    );
    let converted = record.converted(Access::Own, 0);
    let via = (!converted.is_empty()).then(|| {
        target.implement(
            "Via",
            quote! {
                fn with(&self, number: usize, visit: &mut dyn ::core::ops::FnMut(#lib::Ref<'_>)) {
                    match number {
                        #(#converted)*
                        _ => {}
                    }
                }
            },
        )
    });
    quote!(#encode #typed #fields #read #shown #via)
}

/// Whether serde looks past a field of a transparent struct without being told.
fn is_phantom(ty: &Type) -> bool {
    let Type::Path(path) = ty else { return false };
    let last = path.path.segments.last();
    last.is_some_and(|last| last.ident == "PhantomData")
}

/// A struct of one field, which is that field in JSON.
fn wrapper(target: &Target, fields: &Fields) -> Result<TokenStream> {
    let lib = &target.lib;
    if fields.len() > 1 && !target.attrs.transparent {
        return Err(Error::new_spanned(
            &target.ident,
            "a struct of several unnamed fields is a list in JSON, also when only one of them is sent, and has no schema; name the fields, or add `#[serde(transparent)]`",
        ));
    }
    let mut inner: Option<(Member, Type)> = None;
    let mut beside = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let member = match &field.ident {
            Some(ident) => Member::Named(ident.clone()),
            None => Member::Unnamed(Index::from(index)),
        };
        let attrs = Attrs::parse(&field.attrs, target.reads)?;
        let item = format!("field `{}`", member.to_token_stream());
        let ty = &field.ty;
        if attrs.skip || attrs.unsent.is_some() || is_phantom(ty) {
            attrs.check_place(Place::Beside, &item)?;
            let value = match attrs.unsent.as_ref().or(attrs.fallback.as_ref()) {
                Some(Fallback::Path(path)) => quote!(#path()),
                _ => quote!(<#ty as ::core::default::Default>::default()),
            };
            beside.push(quote!(#member: #value));
            continue;
        }
        attrs.check(&item)?;
        attrs.check_place(Place::Inner, &item)?;
        if inner.is_some() {
            return Err(Error::new_spanned(
                &target.ident,
                "a transparent struct is one of its fields in JSON; leave the others out with `#[serde(skip)]`",
            ));
        }
        inner = Some((member, ty.clone()));
    }
    let Some((member, ty)) = inner else {
        return Err(Error::new_spanned(
            &target.ident,
            "there is no field to send",
        ));
    };
    // The other fields start anew with every value that is read, whatever was there before.
    let others = !beside.is_empty();
    let clear = others.then(|| quote!(*self = <Self as #lib::Typed>::blank();));
    let name = target.ident.unraw().to_string();
    let encoded = quote!(<#ty as #lib::Encode>);
    let ty = quote!(<#ty as #lib::Typed>);
    let identity = target.identity();
    let encode = target.implement(
        "Encode",
        quote! {
            const CLASS: #lib::Class = #encoded::CLASS;
            const MAY_MISS: bool = #encoded::MAY_MISS;
            const NULLABLE: bool = #encoded::NULLABLE;
            const OWN_NULL: bool = #encoded::OWN_NULL;
            type Identity = #identity;

            fn node(shapes: &mut #lib::Shapes) -> #lib::Node {
                shapes.wrapper::<Self>(#name, #encoded::node)
            }
            fn field_node(shapes: &mut #lib::Shapes) -> #lib::Node {
                #encoded::field_node(shapes)
            }
            fn view(&self) -> #lib::Ref<'_> {
                #encoded::view(&self.#member)
            }
            fn view_field(&self) -> #lib::Ref<'_> {
                #encoded::view_field(&self.#member)
            }
            fn null() -> #lib::Ref<'static> {
                #encoded::null()
            }
        },
    );
    let typed = target.implement_read(
        "Typed",
        quote! {
            const NEEDS_BLANK: bool = #others || #ty::NEEDS_BLANK;
            const BLANK_DEPTH: usize = 1 + #ty::BLANK_DEPTH;

            fn blank() -> Self {
                const { ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0) };
                Self { #member: #ty::blank(), #(#beside),* }
            }
            #[inline]
            fn read(&mut self, reader: &mut #lib::Reader<'_>) {
                #ty::read(&mut self.#member, reader);
            }
            #[inline]
            fn read_field(&mut self, reader: &mut #lib::Reader<'_>) {
                #ty::read_field(&mut self.#member, reader);
            }
            fn set_null(&mut self) {
                #clear
                #ty::set_null(&mut self.#member);
            }
        },
    );
    Ok(quote!(#encode #typed))
}
