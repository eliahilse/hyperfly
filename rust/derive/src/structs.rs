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
        quote!(#lib::Fields::read_at(self, index, reader)),
    );
    let typed = target.implement(
        "Typed",
        quote! {
            const CLASS: #lib::Class = #lib::Class::Object;
            const NEEDS_BLANK: bool = true;
            const BLANK_DEPTH: usize = #lib::deeper(#depths);

            fn blank() -> Self {
                const { ::core::assert!(<Self as #lib::Typed>::BLANK_DEPTH > 0) };
                #blank
            }
            fn node(shapes: &mut #lib::Shapes) -> #lib::Node {
                shapes.named::<Self>(#name, |shapes| {
                    #lib::Node::Struct(<Self as #lib::Fields>::fields(shapes))
                })
            }
            #[inline(never)]
            fn read(&mut self, reader: &mut #lib::Reader<'_>) {
                #walk
            }
            fn view(&self) -> #lib::Ref<'_> {
                #lib::Ref::Struct(self)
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
            #[allow(unused_variables)]
            fn read_at(&mut self, index: usize, reader: &mut #lib::Reader<'_>) {
                #read
            }
            fn as_struct(&self) -> &dyn #lib::Struct {
                self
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
    quote!(#typed #fields #shown #via)
}

/// A struct of one field, which is that field in JSON.
fn wrapper(target: &Target, fields: &Fields) -> Result<TokenStream> {
    let lib = &target.lib;
    let mut inner: Option<(Member, Type)> = None;
    let mut members = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let member = match &field.ident {
            Some(ident) => Member::Named(ident.clone()),
            None => Member::Unnamed(Index::from(index)),
        };
        let attrs = Attrs::parse(&field.attrs)?;
        let item = format!("field `{}`", member.to_token_stream());
        attrs.check_place(Place::Field, &item)?;
        attrs.check(&item)?;
        let ty = &field.ty;
        if attrs.skip || attrs.unsent.is_some() {
            let value = match attrs.unsent.as_ref().or(attrs.fallback.as_ref()) {
                Some(Fallback::Path(path)) => quote!(#path()),
                _ => quote!(<#ty as ::core::default::Default>::default()),
            };
            members.push(quote!(#member: #value));
            continue;
        }
        if attrs.via.is_some() || attrs.finite {
            return Err(Error::new_spanned(
                field,
                "the only field of a struct is the struct itself in JSON; put the attribute on the struct",
            ));
        }
        if inner.is_some() {
            return Err(Error::new_spanned(
                &target.ident,
                "a struct of several unnamed fields is a list of mixed types in JSON, which has no schema; name the fields",
            ));
        }
        members.push(quote!(#member: <#ty as #lib::Typed>::blank()));
        inner = Some((member, ty.clone()));
    }
    let Some((member, ty)) = inner else {
        return Err(Error::new_spanned(
            &target.ident,
            "there is no field to send",
        ));
    };
    let ty = quote!(<#ty as #lib::Typed>);
    Ok(target.implement(
        "Typed",
        quote! {
            const CLASS: #lib::Class = #ty::CLASS;
            const MAY_MISS: bool = #ty::MAY_MISS;
            const NULLABLE: bool = #ty::NULLABLE;
            const OWN_NULL: bool = #ty::OWN_NULL;
            const NEEDS_BLANK: bool = #ty::NEEDS_BLANK;
            const BLANK_DEPTH: usize = 1 + #ty::BLANK_DEPTH;

            fn blank() -> Self {
                Self { #(#members),* }
            }
            fn node(shapes: &mut #lib::Shapes) -> #lib::Node {
                #ty::node(shapes)
            }
            fn field_node(shapes: &mut #lib::Shapes) -> #lib::Node {
                #ty::field_node(shapes)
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
                #ty::set_null(&mut self.#member);
            }
            fn view(&self) -> #lib::Ref<'_> {
                #ty::view(&self.#member)
            }
            fn view_field(&self) -> #lib::Ref<'_> {
                #ty::view_field(&self.#member)
            }
            fn is_null(&self) -> bool {
                #ty::is_null(&self.#member)
            }
            fn null() -> #lib::Ref<'static> {
                #ty::null()
            }
        },
    ))
}
