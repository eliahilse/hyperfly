//! What `WriteJson` derives: the text goes into one `String`, in the order of the fields.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::Result;

use super::attr::{refuse, Way};
use super::model::{
    written_name, Body, Field, Fields, Kind, Model, Tagging, Variant, FLAT_FUNCTION,
};

pub fn derive(model: &Model) -> Result<TokenStream> {
    if let Some(ty) = &model.attrs.into {
        return Ok(whole(
            model,
            quote! {
                let __value: #ty = ::core::convert::Into::into(::core::clone::Clone::clone(__self));
                __json::WriteJson::write_json(&__value, __out);
            },
        ));
    }
    match &model.body {
        Body::Struct(fields) => Ok(of_struct(model, fields)),
        Body::Enum(variants) => of_enum(model, variants),
    }
}

/// The type writes all of its text itself. `__self` is the value.
fn whole(model: &Model, body: TokenStream) -> TokenStream {
    if model.attrs.remote.is_some() {
        let (ident, vis, this) = (&model.ident, &model.vis, model.this());
        return quote! {
            #[automatically_derived]
            impl #ident {
                #vis fn write_json(__self: &#this, __out: &mut ::std::string::String) {
                    #body
                }
            }
        };
    }
    let of = quote!(__json::WriteJson);
    let header = model.header(Way::Write, &of, &of, &quote!(__json::WriteFields));
    quote! {
        #[automatically_derived]
        #header {
            fn write_json(&self, __out: &mut ::std::string::String) {
                let __self = self;
                #body
            }
        }
    }
}

/// The type writes its fields into a `__record` that somebody opened.
fn record(model: &Model, body: TokenStream) -> TokenStream {
    if model.attrs.remote.is_some() {
        return whole(model, own_record(body));
    }
    let text = whole(model, quote!(__json::write_record(__self, __out)));
    let of = quote!(__json::WriteFields);
    let header = model.header(Way::Write, &of, &quote!(__json::WriteJson), &of);
    quote! {
        #text

        #[automatically_derived]
        #header {
            fn write_fields(&self, __record: &mut __json::Record<'_>) {
                let __self = self;
                #body
            }
        }
    }
}

fn own_record(body: TokenStream) -> TokenStream {
    quote! {
        let mut __fields = __json::Record::new(__out);
        let __record = &mut __fields;
        #body
        __fields.end();
    }
}

fn of_struct(model: &Model, fields: &Fields) -> TokenStream {
    let (this, pattern) = (model.this(), fields.braces());
    let open = quote!(let #this #pattern = __self;);
    if model.attrs.transparent {
        let skipped = fields.all.iter().filter(|field| field.is_skipped());
        let skipped = skipped.map(|field| &field.local);
        let only = fields.all.iter().find(|field| !field.is_skipped());
        let value = only.map(|field| value(field, quote!(__out)));
        return whole(model, quote!(#open #(let _ = #skipped;)* #value));
    }
    match fields.kind {
        Kind::Named => {
            let parts = parts(fields);
            record(model, quote!(#open #parts))
        }
        Kind::Unit => whole(model, quote!(let _ = __self; __out.push_str("null"))),
        Kind::Single => {
            let value = value(&fields.all[0], quote!(__out));
            whole(model, quote!(#open #value))
        }
        Kind::Tuple => {
            let list = list(fields);
            whole(model, quote!(#open #list))
        }
    }
}

fn of_enum(model: &Model, variants: &[Variant]) -> Result<TokenStream> {
    if variants.is_empty() {
        return Ok(whole(model, quote!(match *__self {})));
    }
    if model.attrs.identifier {
        return refuse(model.ident.span(), "`variant_identifier` is only read");
    }
    let tagging = model.tagging()?;
    let this = model.this();
    let arms = variants.iter().map(|variant| {
        let ident = &variant.ident;
        if variant.attrs.skip_writing {
            return refuse(
                ident.span(),
                "a text that leaves out a variant is not known here",
            );
        }
        let pattern = variant.fields.braces();
        let body = match &tagging {
            Tagging::Outside => outside(variant),
            Tagging::Inside(tag) => inside(variant, tag)?,
            Tagging::Beside(tag, content) => beside(variant, tag, content),
            Tagging::Nowhere => content(&variant.fields),
        };
        Ok(quote!(#this::#ident #pattern => { #body }))
    });
    let arms = arms.collect::<Result<Vec<_>>>()?;
    let body = quote!(match __self { #(#arms)* });
    Ok(match tagging {
        Tagging::Inside(_) => record(model, body),
        _ => whole(model, body),
    })
}

fn outside(variant: &Variant) -> TokenStream {
    let name = &variant.name;
    if variant.fields.kind_written() == Kind::Unit {
        let word = format!("\"{name}\"");
        return quote!(__out.push_str(#word););
    }
    let (open, content) = (format!("{{\"{name}\":"), content(&variant.fields));
    quote! {
        __out.push_str(#open);
        #content
        __out.push('}');
    }
}

fn inside(variant: &Variant, tag: &str) -> Result<TokenStream> {
    let tag = format!("{}\"{}\"", written_name(tag), variant.name);
    let fields = match variant.fields.kind_written() {
        Kind::Unit => quote!(),
        Kind::Named => parts(&variant.fields),
        Kind::Single => {
            let only = &variant.fields.all[0];
            if only.attrs.write.is_some() {
                return refuse(only.span, FLAT_FUNCTION);
            }
            let (ty, fields) = (&only.ty, flat(only));
            quote_spanned!(only.span=> const { __json::must_be_there::<#ty>() }; #fields)
        }
        Kind::Tuple => {
            let why = "a list has no place for the tag";
            return refuse(variant.ident.span(), why);
        }
    };
    Ok(quote!(__record.literal(#tag); #fields))
}

fn beside(variant: &Variant, tag: &str, name: &str) -> TokenStream {
    let mut open = format!("{{\"{tag}\":\"{}\"", variant.name);
    if variant.fields.kind_written() == Kind::Unit {
        open.push('}');
        return quote!(__out.push_str(#open););
    }
    open.push_str(&written_name(name));
    let content = content(&variant.fields);
    quote! {
        __out.push_str(#open);
        #content
        __out.push('}');
    }
}

/// The value of a variant, without its name.
fn content(fields: &Fields) -> TokenStream {
    match fields.kind_written() {
        Kind::Unit => quote!(__out.push_str("null");),
        Kind::Single => value(&fields.all[0], quote!(__out)),
        Kind::Tuple => list(fields),
        Kind::Named => own_record(parts(fields)),
    }
}

/// The value behind `field.local` goes into `out`.
fn value(field: &Field, out: TokenStream) -> TokenStream {
    let (local, ty) = (&field.local, &field.ty);
    match &field.attrs.write {
        Some(path) => quote!(#path(#local, #out);),
        None => quote_spanned!(field.span=> <#ty as __json::WriteJson>::write_json(#local, #out);),
    }
}

/// The fields of the value behind `field.local` go into the record.
fn flat(field: &Field) -> TokenStream {
    let (local, ty) = (&field.local, &field.ty);
    quote_spanned!(field.span=> <#ty as __json::WriteFields>::write_fields(#local, __record);)
}

fn parts(fields: &Fields) -> TokenStream {
    let parts = fields.all.iter().map(|field| {
        let local = &field.local;
        if field.attrs.skip_writing {
            return quote!(let _ = #local;);
        }
        if field.attrs.flatten {
            return flat(field);
        }
        let name = written_name(&field.name);
        let value = value(field, quote!(__record.literal(#name)));
        let value = match &field.attrs.omit {
            Some(omit) => quote!(if !#omit(#local) { #value }),
            None => value,
        };
        match field.attrs.keep_null {
            true => quote!(if ::core::option::Option::is_some(#local) { #value }),
            false => value,
        }
    });
    quote!(#(#parts)*)
}

fn list(fields: &Fields) -> TokenStream {
    let skipped = fields.all.iter().filter(|field| field.attrs.skip_writing);
    let skipped = skipped.map(|field| &field.local);
    let entries = fields.written().enumerate().map(|(at, field)| {
        let comma = (at > 0).then(|| quote!(__out.push(',');));
        let value = value(field, quote!(__out));
        quote!(#comma #value)
    });
    quote!(#(let _ = #skipped;)* __out.push('['); #(#entries)* __out.push(']');)
}
