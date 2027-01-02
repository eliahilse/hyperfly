//! The fields of a struct or of a struct variant.

use crate::attrs::{Attrs, Fallback, Place, Rule};
use crate::Target;
use proc_macro2::{Literal, TokenStream, TokenTree};
use quote::{format_ident, quote, ToTokens};
use syn::ext::IdentExt;
use syn::{Error, Field, GenericArgument, Ident, PathArguments, Result, Type};

/// `ON_NULL` of the library, which patterns need as a number.
const ON_NULL: usize = 1 << 13;

enum Role {
    /// Has a place in the schema.
    Travels,
    /// Lends its fields to the struct.
    Flat,
    /// Is known to serde but stays out of the schema.
    Hidden,
    /// Is unknown to serde as well.
    Ignored,
}

struct Member {
    ident: Ident,
    /// The variable of the field where there is no `self` to reach it through.
    binding: Ident,
    ty: Type,
    name: String,
    attrs: Attrs,
    role: Role,
}

pub struct Record<'t> {
    target: &'t Target,
    members: Vec<Member>,
    /// Whether the struct itself has a serde default, which gives every field one.
    defaults: bool,
}

/// What a field that is left out reads as, when its type can be null. The library has the same.
#[derive(Clone, Copy, PartialEq)]
enum Blank {
    Null,
    Default,
    Other,
}

/// How generated code reaches the fields.
#[derive(Clone, Copy)]
pub enum Access {
    /// Through `self`.
    Own,
    /// Through variables that hold the fields.
    Values,
    /// Through variables that refer to the fields.
    Borrowed,
}

/// The `T` of an `Option<T>`, going by how the type is written.
pub fn option(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else { return None };
    let last = path.path.segments.last()?;
    if last.ident != "Option" {
        return None;
    }
    match &last.arguments {
        PathArguments::AngleBracketed(arguments) => match arguments.args.first()? {
            GenericArgument::Type(inner) => Some(inner),
            _ => None,
        },
        _ => None,
    }
}

/// Whether the blank value of a type holds no other value, going by how the type is written. That may
/// be wrong, so it only chooses between the variants of an enum for its blank value, which is read
/// over: a type of another kind with such a name can make the build fail, and nothing else.
pub fn is_shallow(ty: &Type) -> bool {
    const SHALLOW: &[&str] = &[
        "bool", "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize", "f32",
        "f64", "String", "Option", "Vec", "BTreeMap", "HashMap", "BTreeSet", "HashSet", "Map",
        "Value", "Number", "Bytes",
    ];
    match ty {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|last| SHALLOW.iter().any(|name| last.ident == name)),
        _ => false,
    }
}

/// Whether a type is written with this name in it.
pub fn mentions(ty: &impl ToTokens, name: &Ident) -> bool {
    fn within(tokens: TokenStream, name: &Ident) -> bool {
        tokens.into_iter().any(|token| match token {
            TokenTree::Ident(ident) => ident == *name,
            TokenTree::Group(group) => within(group.stream(), name),
            _ => false,
        })
    }
    within(ty.to_token_stream(), name)
}

/// The code with `'static` in place of every lifetime.
fn without_lifetimes(code: TokenStream) -> TokenStream {
    let mut tick = false;
    let tokens = code.into_iter().map(|token| {
        let named = std::mem::replace(
            &mut tick,
            matches!(&token, TokenTree::Punct(punct) if punct.as_char() == '\''),
        );
        match token {
            TokenTree::Ident(ident) if named => Ident::new("static", ident.span()).into(),
            TokenTree::Group(group) => {
                let inner = without_lifetimes(group.stream());
                proc_macro2::Group::new(group.delimiter(), inner).into()
            }
            token => token,
        }
    });
    tokens.collect()
}

/// Whether a name can be a field of a struct (wire-v0 §4.10).
pub fn check_name(name: &str, at: &impl ToTokens) -> Result<()> {
    let index = name == "0"
        || (!name.starts_with('0') && name.parse::<u32>().is_ok_and(|index| index < u32::MAX));
    let digits = !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit());
    if name.is_empty() || name == "__proto__" || (digits && index) {
        return Err(Error::new_spanned(
            at,
            format!("`{name}` cannot be the name of a field in a schema"),
        ));
    }
    Ok(())
}

impl<'t> Record<'t> {
    /// `container` holds the attributes that list the travelling fields.
    pub fn new<'f>(
        target: &'t Target,
        fields: impl IntoIterator<Item = &'f Field>,
        rule: Option<Rule>,
        container: &Attrs,
    ) -> Result<Record<'t>> {
        let mut members: Vec<Member> = Vec::new();
        for (number, field) in fields.into_iter().enumerate() {
            let Some(ident) = field.ident.clone() else {
                return Err(Error::new_spanned(field, "expected a named field"));
            };
            let attrs = Attrs::parse(&field.attrs, target.reads)?;
            attrs.check_place(Place::Field, &format!("field `{ident}`"))?;
            let plain = ident.unraw().to_string();
            let name = match (&attrs.rename, rule) {
                (Some(name), _) => name.clone(),
                (None, Some(rule)) => rule.field(&plain),
                (None, None) => plain,
            };
            let left_out = attrs.unsent.is_some()
                || container
                    .only
                    .as_ref()
                    .is_some_and(|only| !only.contains(&ident));
            let role = if attrs.skip {
                Role::Ignored
            } else if left_out {
                Role::Hidden
            } else if attrs.flatten {
                Role::Flat
            } else {
                Role::Travels
            };
            members.push(Member {
                binding: format_ident!("__field{number}"),
                ty: field.ty.clone(),
                ident,
                name,
                attrs,
                role,
            });
        }
        if let Some(only) = &container.only {
            for name in only {
                if !members.iter().any(|member| member.ident == *name) {
                    return Err(Error::new(name.span(), "there is no field of this name"));
                }
            }
        }
        let record = Record {
            target,
            members,
            defaults: container.fallback.is_some(),
        };
        record.check()?;
        Ok(record)
    }

    fn check(&self) -> Result<()> {
        let mut names: Vec<&str> = Vec::new();
        for member in &self.members {
            let Member {
                ident, name, attrs, ..
            } = member;
            if matches!(member.role, Role::Travels | Role::Flat) {
                attrs.check(&format!("field `{ident}`"))?;
            }
            match member.role {
                Role::Travels => {
                    check_name(name, ident)?;
                    if names.contains(&name.as_str()) {
                        return Err(Error::new(
                            ident.span(),
                            format!("two fields are named `{name}`"),
                        ));
                    }
                    names.push(name);
                    if attrs.finite && attrs.via.is_some() {
                        return Err(Error::new(
                            ident.span(),
                            "`null_if_not_finite` is for a number, not for a converted value",
                        ));
                    }
                    self.check_presence(member)?;
                }
                Role::Flat => {
                    let own = attrs.via.is_some() || attrs.finite || attrs.predicate.is_some();
                    if own || attrs.required || attrs.keep_null {
                        return Err(Error::new(
                            ident.span(),
                            format!("the fields of the flattened `{ident}` travel one by one, so it cannot be left out or converted"),
                        ));
                    }
                    if let Some(parameter) = self.target.generics.type_params().next() {
                        return Err(Error::new(
                            ident.span(),
                            format!("`flatten` needs a type without parameters such as `{}`: its field table is laid out when it is declared", parameter.ident),
                        ));
                    }
                }
                Role::Hidden | Role::Ignored => {}
            }
        }
        Ok(())
    }

    /// Whether `required`, `keep_null` and `blank` agree with what serde does about a missing
    /// field.
    fn check_presence(&self, member: &Member) -> Result<()> {
        let (ident, attrs) = (&member.ident, &member.attrs);
        let refuse = |reason: &str| {
            Err(Error::new(
                ident.span(),
                format!("field `{ident}` {reason}"),
            ))
        };
        let default = attrs.fallback.is_some() || self.defaults;
        if attrs.required && attrs.keep_null {
            return refuse("cannot be `required` and tell null from a missing field");
        }
        if attrs.required && attrs.predicate.is_some() {
            return refuse("is `required`, but `skip_serializing_if` leaves it out");
        }
        if attrs.required && default {
            return refuse("is `required`, but serde has a default for a message without it");
        }
        if attrs.keep_null && attrs.via.is_some() {
            return refuse("cannot have both `keep_null` and `via`: what is converted is a value, and here null and a missing field are told apart as well");
        }
        if attrs.keep_null && attrs.finite {
            return refuse(
                "cannot have both `keep_null` and `null_if_not_finite`: null would mean two things",
            );
        }
        if attrs.blank.is_some() && (default || attrs.required || attrs.keep_null) {
            return refuse(
                "has a value for when it is missing or null, which `blank` would replace",
            );
        }
        let code = |key: &str| key == "with" || key == "deserialize_with";
        let strict = attrs.refusals.iter().any(|refusal| code(&refusal.key));
        if attrs.keep_null && strict && !default && !attrs.ignore_serde {
            return refuse(
                "reads as `None` when it is missing, where serde reports an error; add `#[serde(default)]`",
            );
        }
        Ok(())
    }

    /// Whether a travelling field has this name.
    pub fn has(&self, name: &str) -> bool {
        self.members
            .iter()
            .any(|member| matches!(member.role, Role::Travels) && member.name == name)
    }

    /// Whether a blank value of the struct contains no value of a type it does not know.
    pub fn is_shallow(&self) -> bool {
        self.members.iter().all(|member| {
            !matches!(member.role, Role::Travels | Role::Flat) || is_shallow(&member.ty)
        })
    }

    /// Whether a travelling field is of a type written with this name in it.
    pub fn mentions(&self, name: &Ident) -> bool {
        self.members.iter().any(|member| {
            matches!(member.role, Role::Travels | Role::Flat) && mentions(&member.ty, name)
        })
    }

    fn place(&self, member: &Member, access: Access) -> TokenStream {
        let Member { ident, binding, .. } = member;
        match access {
            Access::Own => quote!(self.#ident),
            Access::Values => quote!(#binding),
            Access::Borrowed => quote!((*#binding)),
        }
    }

    /// The type that travels for a field.
    fn wire(&self, member: &Member) -> TokenStream {
        if member.attrs.keep_null {
            let (lib, ty) = (&self.target.lib, &member.ty);
            return quote!(<#ty as #lib::KeepNull>::Value);
        }
        match (&member.attrs.via, option(&member.ty)) {
            (Some(via), Some(_)) => quote!(::core::option::Option<#via>),
            (Some(via), None) => via.to_token_stream(),
            (None, _) => member.ty.to_token_stream(),
        }
    }

    /// The parts of the field table.
    pub fn parts(&self) -> TokenStream {
        let lib = &self.target.lib;
        let parts = self.members.iter().filter_map(|member| {
            let Member {
                name, attrs, ty, ..
            } = member;
            match member.role {
                Role::Travels if attrs.keep_null => {
                    let wire = self.wire(member);
                    Some(quote!(#lib::Part::Field(#name, const { #lib::kept::<#wire>() })))
                }
                Role::Travels if attrs.required => {
                    let (wire, finite) = (self.wire(member), attrs.finite);
                    Some(quote! {
                        #lib::Part::Field(
                            #name,
                            const {
                                #lib::flags::<#wire>(
                                    #lib::Missing::Refused,
                                    #lib::Blank::Null,
                                    #finite,
                                )
                            },
                        )
                    })
                }
                Role::Travels => {
                    let default = attrs.fallback.is_some() || self.defaults;
                    let missing = match (&attrs.predicate, default) {
                        (Some(_), true) => quote!(Skipped),
                        (Some(_), false) => quote!(Lost),
                        (None, true) => quote!(Default),
                        (None, false) => quote!(Never),
                    };
                    let blank = match self.blank_of(member) {
                        Blank::Null => quote!(Null),
                        Blank::Default => quote!(Default),
                        Blank::Other => quote!(Other),
                    };
                    let (wire, finite) = (self.wire(member), attrs.finite);
                    let mut flags = quote! {
                        #lib::flags::<#wire>(#lib::Missing::#missing, #lib::Blank::#blank, #finite)
                    };
                    if attrs.blank.is_some() {
                        flags = quote!(const { #lib::assert_blank::<#wire>(); #flags });
                    }
                    Some(quote!(#lib::Part::Field(#name, #flags)))
                }
                Role::Flat => Some(quote! {
                    #lib::Part::Flat(<#ty as #lib::Fields>::NAMES, <#ty as #lib::Fields>::TABLE)
                }),
                Role::Hidden if attrs.flatten => None,
                Role::Hidden => Some(quote!(#lib::Part::Hidden(#name))),
                Role::Ignored => None,
            }
        });
        quote!(&[#(#parts),*])
    }

    /// What a field that is missing reads as, if its type can be null.
    fn blank_of(&self, member: &Member) -> Blank {
        match member.attrs.fallback {
            Some(Fallback::Default) => Blank::Default,
            Some(Fallback::Path(_)) => Blank::Other,
            None if self.defaults => Blank::Other,
            None => Blank::Null,
        }
    }

    /// Whether the value of a field is taken for the `Default` of its type when it is null, unless the
    /// library knows that type better. A converted `Option` is one for certain: only that compiles.
    fn is_unsure(&self, member: &Member) -> bool {
        let attrs = &member.attrs;
        let special = attrs.via.is_some() || attrs.finite || attrs.keep_null;
        self.blank_of(member) == Blank::Default && !special
    }

    /// The number of travelling fields, for an array length.
    pub fn count(&self) -> TokenStream {
        let (lib, parts) = (&self.target.lib, self.parts());
        if self.flats().next().is_some() {
            // The length of an array may not depend on a lifetime, and the names do not.
            let parts = without_lifetimes(parts);
            return quote!({ #lib::count(#parts) });
        }
        let count = self.travelling().count();
        Literal::usize_unsuffixed(count).to_token_stream()
    }

    /// The field table, for a constant.
    pub fn table(&self) -> TokenStream {
        let (lib, parts, count) = (&self.target.lib, self.parts(), self.count());
        quote!(&#lib::Table::new(const { &#lib::entries::<#count>(#parts) }, #parts))
    }

    fn travelling(&self) -> impl Iterator<Item = &Member> {
        self.members
            .iter()
            .filter(|member| matches!(member.role, Role::Travels))
    }

    fn flats(&self) -> impl Iterator<Item = &Member> {
        self.members
            .iter()
            .filter(|member| matches!(member.role, Role::Flat))
    }

    /// The flattened types.
    pub fn flat_types(&self) -> impl Iterator<Item = &Type> {
        self.flats().map(|member| &member.ty)
    }

    /// The types of the travelling fields, for a constant.
    pub fn types(&self) -> TokenStream {
        let lib = &self.target.lib;
        if self.flats().next().is_none() {
            let types = self.travelling().map(|member| self.get(member));
            return quote!(&[#(#types),*]);
        }
        // One list for each part, in the order of `Self::parts`.
        let given = self.members.iter().filter_map(|member| match member.role {
            Role::Travels => {
                let get = self.get(member);
                Some(quote!(const { &[#get as #lib::Get] }))
            }
            Role::Flat => {
                let ty = &member.ty;
                Some(quote!(<#ty as #lib::Fields>::TYPES[<__HyperflyUse as #lib::Use>::AT]))
            }
            Role::Hidden if !member.attrs.flatten => Some(quote!(&[])),
            Role::Hidden | Role::Ignored => None,
        });
        let (parts, count) = (self.parts(), self.count());
        quote!(const { &#lib::types::<Self, __HyperflyUse, #count>(#parts, &[#(#given),*]) })
    }

    /// The function that gives the data of a field's type.
    fn get(&self, member: &Member) -> TokenStream {
        let (lib, wire) = (&self.target.lib, self.wire(member));
        match (&member.attrs.via, option(&member.ty)) {
            (Some(via), Some(_)) => {
                return quote!(#lib::converted_option::<#via, __HyperflyUse>());
            }
            (Some(via), None) => return quote!(#lib::converted::<#via, __HyperflyUse>()),
            (None, _) => {}
        }
        let get = self.target.get(&wire);
        // Where a null that the predicate keeps could be taken for the default. A closure can name the
        // parameters of the type, which a function inside the constant cannot.
        if member.attrs.predicate.is_some() && self.is_unsure(member) {
            let ty = &member.ty;
            return quote! {
                if <__HyperflyUse as #lib::Use>::SCHEMA || !#lib::unsure::<#wire>() {
                    #get as #lib::Get
                } else {
                    || const {
                        &#lib::Shape::Wrapper(
                            ::core::option::Option::None,
                            const {
                                &#lib::Wrapper {
                                    inner: #get,
                                    kind: #lib::Kind::Default(|| {
                                        #[allow(unused_imports)]
                                        use #lib::{NullDefault as _, UnknownDefault as _};
                                        (&&#lib::Pick::<#ty>::NEW).is_null()
                                    }),
                                }
                            },
                        )
                    }
                }
            };
        }
        match member.attrs.fallback.is_some() || self.defaults {
            true => get,
            false => quote!(#lib::asked::<#wire, __HyperflyUse>()),
        }
    }

    /// The fields that serde knows and that do not travel: their names, each with the number of
    /// travelling ones before it.
    /// A schema does without them.
    pub fn hidden(&self) -> TokenStream {
        let lib = &self.target.lib;
        let (mut before, mut hidden) = (0, Vec::new());
        for Member {
            name, attrs, role, ..
        } in &self.members
        {
            match role {
                Role::Travels => before += 1,
                Role::Hidden if !attrs.flatten => {
                    let before = Literal::usize_unsuffixed(before);
                    hidden.push(quote!((#name, #before)));
                }
                _ => {}
            }
        }
        if hidden.is_empty() {
            return quote!(&[]);
        }
        quote!(if <__HyperflyUse as #lib::Use>::SCHEMA { &[] } else { &[#(#hidden),*] })
    }

    /// How serde reads the fields: whether it refuses others, which `closed` says, and whether it
    /// reads them from a list as well, if `listed` says that the form of the struct allows it.
    pub fn rules(&self, closed: bool, listed: bool) -> TokenStream {
        let lib = &self.target.lib;
        let flat = |member: &Member| member.attrs.flatten && !member.attrs.skip;
        let list = match listed && !self.members.iter().any(flat) {
            true => quote!(#lib::LISTED),
            false => quote!(0),
        };
        match closed {
            true => quote!(#lib::CLOSED | #list),
            false => list,
        }
    }

    /// How many elements serde needs to read the fields from a list: all up to the last one without
    /// a default.
    pub fn least(&self) -> Literal {
        let known = |member: &&Member| !matches!(member.role, Role::Ignored);
        let needed = |member: &Member| member.attrs.fallback.is_none() && !self.defaults;
        let members = self.members.iter().filter(known).enumerate();
        let last = members.filter(|(_, member)| needed(member)).last();
        Literal::usize_unsuffixed(last.map_or(0, |(at, _)| at + 1))
    }

    /// The fields as data, for a constant, with the rules that [`Self::rules`] gives.
    pub fn data(&self, rules: TokenStream) -> TokenStream {
        let (lib, hidden, least) = (&self.target.lib, self.hidden(), self.least());
        let (parts, count, table, types) = (self.parts(), self.count(), self.table(), self.types());
        quote! {
            const {
                &#lib::Record {
                    names: const { &#lib::names::<#count>(#parts) },
                    types: #types,
                    table: #table,
                    hidden: #hidden,
                    rules: #rules,
                    least: #least,
                }
            }
        }
    }

    /// Statements that read the field `index` of `reader`.
    pub fn read(&self, access: Access) -> TokenStream {
        let lib = &self.target.lib;
        let mut arms = Vec::new();
        for (at, member) in self.travelling().enumerate() {
            let (place, attrs) = (self.place(member, access), &member.attrs);
            let index = Literal::usize_unsuffixed(at);
            if attrs.keep_null {
                let null = Literal::usize_unsuffixed(ON_NULL + at);
                arms.push(quote! {
                    #index => #lib::ReadKept::read_kept(&mut #place, reader),
                    #null => #lib::ReadKept::set_kept(&mut #place),
                });
                continue;
            }
            let read = match (&attrs.via, option(&member.ty)) {
                (Some(via), Some(inner)) => {
                    quote!(#lib::read_via_option::<#inner, #via>(&mut #place, reader))
                }
                (Some(via), None) => {
                    let ty = &member.ty;
                    quote!(#lib::read_via::<#ty, #via>(&mut #place, reader))
                }
                (None, _) if attrs.fallback.is_some() || self.defaults => {
                    quote!(#lib::refill(&mut #place, reader))
                }
                (None, _) => quote!(#lib::Typed::read_field(&mut #place, reader)),
            };
            arms.push(quote!(#index => #read,));
            // Keep in step with `flags` of the library.
            let null = match (self.blank_of(member), &attrs.via) {
                _ if attrs.finite => quote!(#lib::Finite::not_finite(&mut #place)),
                (Blank::Null, _) | (Blank::Default, Some(_)) => continue,
                (_, None) => quote!(#lib::Typed::set_null(&mut #place)),
                (Blank::Other, Some(_)) if option(&member.ty).is_some() => {
                    quote!(#place = ::core::option::Option::None)
                }
                (Blank::Other, Some(_)) => continue,
            };
            let index = Literal::usize_unsuffixed(ON_NULL + at);
            // Most types with a default need no code for this.
            let guard = self.is_unsure(member).then(|| {
                let wire = self.wire(member);
                quote!(if #lib::unsure::<#wire>())
            });
            arms.push(quote!(#index #guard => #null,));
        }
        let own = Literal::usize_unsuffixed(self.travelling().count());
        let mut rest = TokenStream::new();
        for member in self.flats().collect::<Vec<_>>().into_iter().rev() {
            let (place, ty) = (self.place(member, access), &member.ty);
            let read = quote!(#lib::ReadFields::read_at(&mut #place, index, reader));
            rest = if rest.is_empty() {
                read
            } else {
                quote! {
                    match #lib::beyond::<#ty>(index) {
                        ::core::option::Option::None => #read,
                        ::core::option::Option::Some(index) => #rest,
                    }
                }
            };
        }
        if !rest.is_empty() {
            rest = quote!({ let index = index - #own; #rest });
        } else {
            rest = quote!({});
        }
        quote! {
            match index {
                #(#arms)*
                _ => #rest
            }
        }
    }

    /// The field `index` as a `Ref`. `number` is added to the numbers of converted fields.
    pub fn view(&self, access: Access, number: usize) -> TokenStream {
        let lib = &self.target.lib;
        let arms = self.travelling().enumerate().map(|(at, member)| {
            let (place, attrs) = (self.place(member, access), &member.attrs);
            let number = Literal::usize_unsuffixed(number + at);
            let index = Literal::usize_unsuffixed(at);
            let mut view = if attrs.via.is_some() {
                quote!(#lib::Ref::Via(self, #number))
            } else if attrs.finite {
                quote!(#lib::Finite::finite(&#place))
            } else if attrs.keep_null {
                quote!(#lib::KeepNull::kept(&#place))
            } else {
                quote!(#lib::Encode::view_field(&#place))
            };
            if attrs.predicate.is_some() && self.is_unsure(member) {
                let ty = &member.ty;
                view = quote! {{
                    #[allow(unused_imports)]
                    use #lib::{NullDefault as _, UnknownDefault as _};
                    #lib::kept_null::<#ty>(#view, || (&&#lib::Pick::<#ty>::NEW).is_null())
                }};
            }
            if let Some(predicate) = &attrs.predicate {
                view = quote! {
                    if #predicate(&#place) { #lib::Ref::Absent } else { #view }
                };
            }
            quote!(#index => #view,)
        });
        let own = Literal::usize_unsuffixed(self.travelling().count());
        let mut rest = TokenStream::new();
        for member in self.flats().collect::<Vec<_>>().into_iter().rev() {
            let (place, ty) = (self.place(member, access), &member.ty);
            let view = quote!(#lib::Fields::as_struct(&#place).at(index));
            rest = if rest.is_empty() {
                view
            } else {
                quote! {
                    match #lib::beyond::<#ty>(index) {
                        ::core::option::Option::None => #view,
                        ::core::option::Option::Some(index) => #rest,
                    }
                }
            };
        }
        if rest.is_empty() {
            rest = quote!(#lib::Ref::Absent);
        } else {
            rest = quote!({ let index = index - #own; #rest });
        }
        quote! {
            match index {
                #(#arms)*
                _ => #rest,
            }
        }
    }

    /// Match arms that show the converted fields, by the numbers [`Self::view`] gave them.
    pub fn converted(&self, access: Access, number: usize) -> Vec<TokenStream> {
        let lib = &self.target.lib;
        let mut arms = Vec::new();
        for (at, member) in self.travelling().enumerate() {
            let Some(via) = &member.attrs.via else {
                continue;
            };
            let (place, wire) = (self.place(member, access), self.wire(member));
            let number = Literal::usize_unsuffixed(number + at);
            let clone = quote!(::core::clone::Clone::clone(&#place));
            let value = match option(&member.ty) {
                Some(inner) => quote! {
                    ::core::option::Option::map(
                        #clone,
                        <#inner as ::core::convert::Into<#via>>::into,
                    )
                },
                None => quote!(::core::convert::Into::into(#clone)),
            };
            arms.push(quote! {
                #number => {
                    let value: #wire = #value;
                    visit(#lib::Encode::view_field(&value));
                }
            });
        }
        arms
    }

    /// The value a field has before it is read, or `None` when the default of the whole struct
    /// gives it.
    fn blank(&self, member: &Member) -> Option<TokenStream> {
        let (lib, ty, attrs) = (&self.target.lib, &member.ty, &member.attrs);
        let given = [&attrs.blank, &attrs.unsent, &attrs.fallback];
        for fallback in given.into_iter().flatten() {
            if let Fallback::Path(path) = fallback {
                return Some(quote!(#path()));
            }
        }
        if attrs.blank.is_some() || attrs.fallback.is_some() {
            return Some(quote!(<#ty as ::core::default::Default>::default()));
        }
        if self.defaults {
            return None;
        }
        Some(match member.role {
            Role::Travels | Role::Flat if attrs.via.is_none() => {
                quote!(<#ty as #lib::Typed>::blank())
            }
            _ => quote!((&&#lib::Pick::<#ty>::NEW).pick()),
        })
    }

    /// The nesting of the blank values, as a list of numbers.
    pub fn depths(&self) -> TokenStream {
        let lib = &self.target.lib;
        let types = self.members.iter().filter_map(|member| {
            let own = matches!(member.role, Role::Travels | Role::Flat)
                && member.attrs.via.is_none()
                && member.attrs.fallback.is_none()
                && member.attrs.blank.is_none()
                && !self.defaults;
            own.then_some(&member.ty)
        });
        quote!(&[#(<#types as #lib::Typed>::BLANK_DEPTH),*])
    }

    /// A blank value; `path` names the struct or variant and `base` is the default of the whole
    /// struct.
    pub fn build_blank(&self, path: TokenStream, base: Option<TokenStream>) -> TokenStream {
        let lib = &self.target.lib;
        let fields = self.members.iter().filter_map(|member| {
            let (ident, blank) = (&member.ident, self.blank(member)?);
            Some((ident, blank))
        });
        let (idents, blanks): (Vec<_>, Vec<_>) = fields.unzip();
        let pick = quote! {
            #[allow(unused_imports)]
            use #lib::{PickBlank as _, PickDefault as _};
        };
        match base {
            Some(base) => quote! {{
                #pick
                #[allow(unused_mut)]
                let mut value: Self = #base;
                #(value.#idents = #blanks;)*
                value
            }},
            None => quote! {{
                #pick
                #path { #(#idents: #blanks),* }
            }},
        }
    }

    /// Statements that read the whole struct from `reader`, through `read`.
    pub fn walk(&self, table: TokenStream, read: TokenStream) -> TokenStream {
        let lib = &self.target.lib;
        quote! {
            let mut walk = reader.fields(#table);
            loop {
                match reader.next(&mut walk) {
                    #lib::DONE => break,
                    index => #read,
                }
            }
        }
    }

    /// An expression that reads a struct variant, which `held` puts in the only field of another
    /// struct.
    pub fn take(&self, path: TokenStream, held: bool) -> TokenStream {
        let lib = &self.target.lib;
        let bindings = self.members.iter().map(|member| &member.binding);
        let idents = self.members.iter().map(|member| &member.ident);
        let blanks = self.members.iter().map(|member| {
            let (binding, blank) = (&member.binding, self.blank(member));
            quote! {
                #[allow(unused_mut)]
                let mut #binding = #blank;
            }
        });
        let table = self.table();
        let mut walk = self.walk(quote!(const { #table }), self.read(Access::Values));
        if held {
            walk = quote! {
                let mut held = reader.fields(#lib::Table::ONE);
                while reader.next(&mut held) != #lib::DONE {
                    #walk
                }
            };
        }
        quote! {{
            #[allow(unused_imports)]
            use #lib::{PickBlank as _, PickDefault as _};
            #(#blanks)*
            #walk
            #path { #(#idents: #bindings),* }
        }}
    }

    /// A pattern that binds the travelling fields of a struct variant by reference.
    pub fn pattern(&self, path: TokenStream) -> TokenStream {
        let seen = self
            .members
            .iter()
            .filter(|member| matches!(member.role, Role::Travels | Role::Flat));
        let fields = seen.map(|member| {
            let Member { ident, binding, .. } = member;
            quote!(#ident: #binding)
        });
        quote!(#path { #(#fields,)* .. })
    }

    /// Where to report a problem with the fields as a whole.
    pub fn span(&self) -> proc_macro2::Span {
        self.members
            .first()
            .map_or(self.target.ident.span(), |member| member.ident.span())
    }
}
