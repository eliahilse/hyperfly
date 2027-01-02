//! The serde and hyperfly attributes of a container, a variant or a field.

use proc_macro2::{Span, TokenStream};
use syn::meta::ParseNestedMeta;
use syn::parse::Parse;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Attribute, Error, ExprPath, Ident, LitStr, Path, Result, Token, Type, WhereClause};

/// Where a value comes from when the input does not have it.
pub enum Fallback {
    /// `default`: the `Default` of its type.
    Default,
    /// `default = "path"`: a call of this function.
    Path(ExprPath),
}

/// A serde attribute the schema cannot express, kept until it is known whether it matters.
pub struct Refusal {
    pub span: Span,
    pub key: String,
    pub reason: &'static str,
}

#[derive(Clone, Copy, PartialEq)]
enum Family {
    Serde,
    Hyperfly,
}

/// Where attributes stand, with those that mean something there.
#[derive(Clone, Copy)]
pub enum Place {
    /// A struct with named fields.
    Struct,
    /// A struct that is its only field.
    Wrapper,
    Enum,
    /// A type that travels as another one: its own form does not matter.
    Converted,
    /// A variant with named fields.
    Record,
    /// Any other variant.
    Variant,
    Field,
    /// The only field of a struct or variant, which is the struct or variant itself in JSON.
    Inner,
    /// A field that a struct which is its only field leaves out.
    Beside,
}

impl Place {
    /// The attributes of serde and those of hyperfly.
    fn allowed(self) -> (&'static [&'static str], &'static [&'static str]) {
        const BOTH: &[&str] = &["bound", "crate", "ignore_serde", "name"];
        match self {
            Place::Struct => (
                &[
                    "rename",
                    "rename_all",
                    "default",
                    "deny_unknown_fields",
                    "bound",
                    "crate",
                    "expecting",
                ],
                &["bound", "crate", "ignore_serde", "name", "only"],
            ),
            Place::Wrapper => (
                &[
                    "rename",
                    "rename_all",
                    "transparent",
                    "deny_unknown_fields",
                    "bound",
                    "crate",
                    "expecting",
                ],
                BOTH,
            ),
            Place::Enum => (
                &[
                    "rename",
                    "rename_all",
                    "rename_all_fields",
                    "tag",
                    "content",
                    "untagged",
                    "deny_unknown_fields",
                    "bound",
                    "crate",
                    "expecting",
                ],
                &["bound", "content", "crate", "ignore_serde", "name", "tag"],
            ),
            Place::Converted => (
                &[],
                &["bound", "crate", "ignore_serde", "name", "via", "blank"],
            ),
            Place::Record => (
                &[
                    "rename",
                    "rename_all",
                    "skip",
                    "skip_serializing",
                    "other",
                    "bound",
                ],
                &["blank", "ignore_serde", "only"],
            ),
            Place::Variant => (
                &[
                    "rename",
                    "rename_all",
                    "skip",
                    "skip_serializing",
                    "other",
                    "bound",
                ],
                &["blank", "ignore_serde"],
            ),
            Place::Field => (
                &[
                    "rename",
                    "default",
                    "flatten",
                    "skip",
                    "skip_serializing",
                    "skip_serializing_if",
                    "bound",
                ],
                &[
                    "blank",
                    "ignore_serde",
                    "keep_null",
                    "null_if_not_finite",
                    "required",
                    "skip",
                    "via",
                ],
            ),
            Place::Inner => (&["bound"], &["ignore_serde"]),
            Place::Beside => (
                &["bound", "default", "skip", "skip_serializing"],
                &["ignore_serde", "skip"],
            ),
        }
    }
}

/// How serde turns a Rust name into a JSON name.
#[derive(Clone, Copy)]
pub enum Rule {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

impl Rule {
    pub fn parse(text: &LitStr) -> Result<Rule> {
        Ok(match text.value().as_str() {
            "lowercase" => Rule::Lower,
            "UPPERCASE" => Rule::Upper,
            "PascalCase" => Rule::Pascal,
            "camelCase" => Rule::Camel,
            "snake_case" => Rule::Snake,
            "SCREAMING_SNAKE_CASE" => Rule::ScreamingSnake,
            "kebab-case" => Rule::Kebab,
            "SCREAMING-KEBAB-CASE" => Rule::ScreamingKebab,
            _ => {
                return Err(Error::new(
                    text.span(),
                    "serde has no rename rule of this name",
                ))
            }
        })
    }

    fn either(text: Option<LitStr>) -> Result<Option<Rule>> {
        text.map(|text| Rule::parse(&text)).transpose()
    }

    /// The name of a field written in `snake_case`.
    pub fn field(self, name: &str) -> String {
        match self {
            Rule::Lower | Rule::Snake => name.to_owned(),
            Rule::Upper | Rule::ScreamingSnake => name.to_ascii_uppercase(),
            Rule::Pascal => {
                let mut out = String::new();
                let mut start = true;
                for letter in name.chars() {
                    if letter == '_' {
                        start = true;
                    } else if start {
                        out.push(letter.to_ascii_uppercase());
                        start = false;
                    } else {
                        out.push(letter);
                    }
                }
                out
            }
            Rule::Camel => lower_first(&Rule::Pascal.field(name)),
            Rule::Kebab => name.replace('_', "-"),
            Rule::ScreamingKebab => Rule::ScreamingSnake.field(name).replace('_', "-"),
        }
    }

    /// The name of a variant written in `PascalCase`.
    pub fn variant(self, name: &str) -> String {
        match self {
            Rule::Pascal => name.to_owned(),
            Rule::Lower => name.to_ascii_lowercase(),
            Rule::Upper => name.to_ascii_uppercase(),
            Rule::Camel => lower_first(name),
            Rule::Snake => {
                let mut out = String::new();
                for (at, letter) in name.char_indices() {
                    if at > 0 && letter.is_uppercase() {
                        out.push('_');
                    }
                    out.push(letter.to_ascii_lowercase());
                }
                out
            }
            Rule::ScreamingSnake => Rule::Snake.variant(name).to_ascii_uppercase(),
            Rule::Kebab => Rule::Snake.variant(name).replace('_', "-"),
            Rule::ScreamingKebab => Rule::ScreamingSnake.variant(name).replace('_', "-"),
        }
    }
}

fn lower_first(name: &str) -> String {
    let mut letters = name.chars();
    match letters.next() {
        Some(first) => first.to_ascii_lowercase().to_string() + letters.as_str(),
        None => String::new(),
    }
}

/// What the attributes of one item say. Which of them may stand where is checked by the caller.
#[derive(Default)]
pub struct Attrs {
    pub rename: Option<String>,
    pub rename_all: Option<Rule>,
    pub rename_all_fields: Option<Rule>,
    /// The `tag` and `content` of serde. What the schema has is [`Attrs::tag`] and
    /// [`Attrs::content`].
    pub serde_tag: Option<LitStr>,
    pub serde_content: Option<LitStr>,
    pub untagged: bool,
    pub flatten: bool,
    pub transparent: bool,
    pub fallback: Option<Fallback>,
    pub predicate: Option<ExprPath>,
    /// `deny_unknown_fields`, which a message needs no check for.
    pub closed: bool,
    /// `other`: the variant that serde reads an unknown name as.
    pub other: bool,
    pub skip: bool,
    /// `skip_serializing` on a type that is only written, where it means the same as `skip`.
    unwritten: bool,
    /// The type of `from` or `try_from`, and whether it is `from`.
    pub from: Option<(Type, bool)>,
    pub into: Option<Type>,
    pub refusals: Vec<Refusal>,
    /// The attributes that were given, for [`Attrs::check_place`].
    given: Vec<(Family, Span, String)>,

    pub ignore_serde: bool,
    /// The `tag` and `content` of hyperfly, for an enum that has neither in its JSON.
    pub own_tag: Option<LitStr>,
    pub own_content: Option<LitStr>,
    pub krate: Option<Path>,
    /// The name of the type as a definition of a schema.
    pub name: Option<LitStr>,
    pub bound: Option<WhereClause>,
    pub via: Option<Type>,
    pub finite: bool,
    /// The field is always there, also when it is an `Option` that is null.
    pub required: bool,
    /// The field is an `Option<Option<T>>`, whose outer `None` is a missing field.
    pub keep_null: bool,
    pub blank: Option<Fallback>,
    pub unsent: Option<Fallback>,
    pub only: Option<Vec<Ident>>,
}

fn text(meta: &ParseNestedMeta) -> Result<LitStr> {
    meta.value()?.parse()
}

fn parsed<T: Parse>(meta: &ParseNestedMeta) -> Result<T> {
    text(meta)?.parse()
}

/// `key = "value"`, or `key(serialize = "a", deserialize = "b")` when both sides agree. Names that
/// differ by direction have no single name on the wire. A type that is not read has the first one.
fn both_ways(meta: &ParseNestedMeta, reads: bool) -> Result<Option<LitStr>> {
    if meta.input.peek(Token![=]) {
        return text(meta).map(Some);
    }
    let mut sides: [Option<LitStr>; 2] = [None, None];
    meta.parse_nested_meta(|side| {
        let at = usize::from(side.path.is_ident("deserialize"));
        if at == 0 && !side.path.is_ident("serialize") {
            return Err(side.error("expected `serialize` or `deserialize`"));
        }
        sides[at] = Some(text(&side)?);
        Ok(())
    })?;
    match sides {
        [write, _] if !reads => Ok(write),
        [Some(write), Some(read)] if write.value() == read.value() => Ok(Some(write)),
        _ => Err(meta.error("hyperfly needs one name for both directions")),
    }
}

/// Skips the value of an attribute that is not looked at.
fn skip_value(meta: &ParseNestedMeta) -> Result<()> {
    if meta.input.peek(Token![=]) {
        meta.value()?.parse::<syn::Expr>()?;
    } else if meta.input.peek(syn::token::Paren) {
        let inner;
        syn::parenthesized!(inner in meta.input);
        inner.parse::<TokenStream>()?;
    }
    Ok(())
}

fn fallback(meta: &ParseNestedMeta) -> Result<Fallback> {
    Ok(if meta.input.peek(Token![=]) {
        Fallback::Path(parsed(meta)?)
    } else {
        Fallback::Default
    })
}

impl Attrs {
    /// `reads` says whether the type is also read. What serde has for reading does not matter to
    /// one that is not.
    pub fn parse(attributes: &[Attribute], reads: bool) -> Result<Attrs> {
        let mut attrs = Attrs::default();
        for attribute in attributes {
            if attribute.path().is_ident("serde") {
                attribute.parse_nested_meta(|meta| attrs.serde(&meta, reads))?;
            } else if attribute.path().is_ident("hyperfly") {
                attribute.parse_nested_meta(|meta| attrs.hyperfly(&meta, reads))?;
            }
        }
        attrs.skip |= attrs.unwritten && !attrs.ignore_serde;
        Ok(attrs)
    }

    fn serde(&mut self, meta: &ParseNestedMeta, reads: bool) -> Result<()> {
        let key = match meta.path.get_ident() {
            Some(key) => key.to_string(),
            None => return Err(meta.error("not a serde attribute")),
        };
        const READING: &[&str] = &[
            "alias",
            "borrow",
            "deserialize_with",
            "from",
            "skip_deserializing",
            "try_from",
        ];
        if !reads && READING.contains(&key.as_str()) {
            return skip_value(meta);
        }
        let place = (Family::Serde, meta.path.span(), key.clone());
        self.given.push(place);
        let reason = match key.as_str() {
            "rename" => {
                self.rename = both_ways(meta, reads)?.map(|name| name.value());
                return Ok(());
            }
            "rename_all" => {
                self.rename_all = Rule::either(both_ways(meta, reads)?)?;
                return Ok(());
            }
            "rename_all_fields" => {
                self.rename_all_fields = Rule::either(both_ways(meta, reads)?)?;
                return Ok(());
            }
            "tag" => {
                self.serde_tag = Some(text(meta)?);
                return Ok(());
            }
            "content" => {
                self.serde_content = Some(text(meta)?);
                return Ok(());
            }
            "untagged" => {
                self.untagged = true;
                return Ok(());
            }
            "flatten" => {
                self.flatten = true;
                return Ok(());
            }
            "transparent" => {
                self.transparent = true;
                return Ok(());
            }
            "default" => {
                self.fallback = Some(fallback(meta)?);
                return Ok(());
            }
            "skip_serializing_if" => {
                self.predicate = Some(parsed(meta)?);
                return Ok(());
            }
            "skip" => {
                self.skip = true;
                return Ok(());
            }
            "skip_serializing" if !reads => {
                self.unwritten = true;
                return Ok(());
            }
            "from" | "try_from" => {
                self.from = Some((parsed(meta)?, key == "from"));
                return Ok(());
            }
            "into" => {
                self.into = Some(parsed(meta)?);
                return Ok(());
            }
            // A schema is closed, so unknown fields cannot arrive in a message. An `other` variant is
            // written under its own name and nothing else reaches it there.
            "deny_unknown_fields" => {
                self.closed = true;
                return Ok(());
            }
            "other" => {
                self.other = true;
                return Ok(());
            }
            // These are about serde's code.
            "bound" | "crate" | "expecting" => return skip_value(meta),
            "with" | "serialize_with" => {
                "calls code that only serde can run; convert the field with \
                 `#[hyperfly(via = \"Type\")]`, or add `#[hyperfly(ignore_serde)]` when the code \
                 only changes how the JSON looks"
            }
            "deserialize_with" => {
                "calls code that only serde can run; convert the field with \
                 `#[hyperfly(via = \"Type\")]`, or say `#[hyperfly(required)]` when the code \
                 refuses a missing `Option`, `#[hyperfly(keep_null)]` when it tells null from a \
                 missing field, or `#[hyperfly(ignore_serde)]` when it only changes how the JSON \
                 looks"
            }
            "alias" => {
                "is a second name, and the schema has one; add `#[hyperfly(ignore_serde)]` when \
                 no peer writes it any more"
            }
            "skip_serializing" | "skip_deserializing" => {
                "holds for one direction only; use `#[hyperfly(skip)]` for a field that never \
                 travels, or `#[hyperfly(ignore_serde)]` for one that always does"
            }
            "borrow" | "remote" | "getter" => "has no counterpart in hyperfly",
            _ => "is not known to hyperfly",
        };
        // Its own message says more than that it is out of place.
        self.given.pop();
        self.refusals.push(Refusal {
            span: meta.path.span(),
            key,
            reason,
        });
        skip_value(meta)
    }

    fn hyperfly(&mut self, meta: &ParseNestedMeta, reads: bool) -> Result<()> {
        let key = meta.path.get_ident().map(Ident::to_string);
        if let Some(key) = &key {
            self.given
                .push((Family::Hyperfly, meta.path.span(), key.clone()));
        }
        match key.as_deref() {
            Some("ignore_serde") => self.ignore_serde = true,
            Some("tag") => self.own_tag = Some(text(meta)?),
            Some("content") => self.own_content = Some(text(meta)?),
            Some("crate") => self.krate = Some(parsed(meta)?),
            Some("name") => {
                let name = text(meta)?;
                if name.value().is_empty() {
                    return Err(Error::new(name.span(), "a definition needs a name"));
                }
                self.name = Some(name);
            }
            Some("bound") => {
                let text = text(meta)?;
                self.bound = Some(syn::parse_str(&format!("where {}", text.value())).map_err(
                    |error| Error::new(text.span(), format!("not a list of bounds: {error}")),
                )?);
            }
            Some("via") => self.via = Some(parsed(meta)?),
            Some("null_if_not_finite") => self.finite = true,
            Some("required") => self.required = true,
            Some("keep_null") => self.keep_null = true,
            Some("blank") if !reads => {
                return Err(meta.error("`blank` is for reading, and this type is only written"))
            }
            Some("blank") => self.blank = Some(fallback(meta)?),
            Some("skip") => self.unsent = Some(fallback(meta)?),
            Some("only") => {
                let names;
                syn::parenthesized!(names in meta.input);
                let names = Punctuated::<Ident, Token![,]>::parse_terminated(&names)?;
                self.only = Some(names.into_iter().collect());
            }
            _ => {
                return Err(meta.error(
                    "expected `skip`, `only`, `required`, `keep_null`, `via`, `tag`, `content`, \
                     `null_if_not_finite`, `ignore_serde`, `name`, `blank`, `bound` or `crate`",
                ))
            }
        }
        Ok(())
    }

    /// The field that names the variant of an enum in the schema.
    pub fn tag(&self) -> Option<&LitStr> {
        self.own_tag.as_ref().or(self.serde_tag.as_ref())
    }

    /// The field that holds the variant of an enum in the schema.
    pub fn content(&self) -> Option<&LitStr> {
        self.own_content.as_ref().or(self.serde_content.as_ref())
    }

    /// Reports the first attribute that means nothing where it stands. serde refuses its own ones
    /// as well, but only when the type derives its traits too.
    pub fn check_place(&self, place: Place, item: &str) -> Result<()> {
        let (serde, hyperfly) = place.allowed();
        let converted = matches!(place, Place::Converted);
        for (family, span, key) in &self.given {
            let (name, allowed, waved) = match family {
                Family::Serde => ("serde", serde, converted || self.ignore_serde),
                Family::Hyperfly => ("hyperfly", hyperfly, false),
            };
            if !waved && !allowed.contains(&key.as_str()) {
                return Err(Error::new(
                    *span,
                    format!("{name} attribute `{key}` has no meaning on {item}"),
                ));
            }
        }
        Ok(())
    }

    /// Reports the first serde attribute the schema cannot express, unless the item says that it
    /// does not matter.
    pub fn check(&self, item: &str) -> Result<()> {
        for Refusal { span, key, reason } in &self.refusals {
            // What each attribute of hyperfly says in place of the code.
            let said = match key.as_str() {
                "with" => self.via.is_some() || self.keep_null,
                "serialize_with" => self.via.is_some(),
                "deserialize_with" => self.via.is_some() || self.keep_null || self.required,
                _ => false,
            };
            if self.ignore_serde || said {
                continue;
            }
            return Err(Error::new(
                *span,
                format!("serde attribute `{key}` on {item} {reason}"),
            ));
        }
        Ok(())
    }
}
