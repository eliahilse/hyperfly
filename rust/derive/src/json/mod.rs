//! Derives `WriteJson` and `ReadJson` of `hyperfly_core::json`. Both read the `#[serde(...)]`
//! attributes of the type and make the text that serde_json makes of it, to the byte. An attribute
//! they do not know does not compile.

mod attr;
mod model;
mod read;
#[cfg(test)]
mod tests;
mod write;

use proc_macro2::TokenStream;
use quote::{quote, ToTokens};
use syn::{DeriveInput, Result};

use attr::Way;
use model::Model;

pub fn write_json(input: DeriveInput) -> Result<TokenStream> {
    derive(input, Way::Write, write::derive)
}

pub fn read_json(input: DeriveInput) -> Result<TokenStream> {
    derive(input, Way::Read, read::derive)
}

fn derive(
    input: DeriveInput,
    way: Way,
    make: fn(&Model) -> Result<TokenStream>,
) -> Result<TokenStream> {
    let model = Model::read(input, way)?;
    let code = make(&model)?;
    let krate = match &model.attrs.krate {
        Some(path) => path.to_token_stream(),
        None => quote!(::hyperfly_core),
    };
    Ok(quote! {
        const _: () = {
            use #krate::json::derive as __json;
            #code
        };
    })
}
