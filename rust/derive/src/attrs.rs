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
    fn parse(text: &LitStr) -> Result<Rule> {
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
    pub tag: Option<LitStr>,
    pub untagged: bool,
    pub flatten: bool,
    pub transparent: bool,
    pub fallback: Option<Fallback>,
    pub predicate: Option<ExprPath>,
    pub skip: bool,
    /// The type of `from` or `try_from`, and whether it is `from`.
    pub from: Option<(Type, bool)>,
    pub into: Option<Type>,
    pub refusals: Vec<Refusal>,

    pub ignore_serde: bool,
    pub krate: Option<Path>,
    pub bound: Option<WhereClause>,
    pub via: Option<Type>,
    pub finite: bool,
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
/// differ by direction have no single name on the wire.
fn both_ways(meta: &ParseNestedMeta) -> Result<LitStr> {
    if meta.input.peek(Token![=]) {
        return text(meta);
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
        [Some(write), Some(read)] if write.value() == read.value() => Ok(write),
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
    pub fn parse(attributes: &[Attribute]) -> Result<Attrs> {
        let mut attrs = Attrs::default();
        for attribute in attributes {
            if attribute.path().is_ident("serde") {
                attribute.parse_nested_meta(|meta| attrs.serde(&meta))?;
            } else if attribute.path().is_ident("hyperfly") {
                attribute.parse_nested_meta(|meta| attrs.hyperfly(&meta))?;
            }
        }
        Ok(attrs)
    }

    fn serde(&mut self, meta: &ParseNestedMeta) -> Result<()> {
        let key = match meta.path.get_ident() {
            Some(key) => key.to_string(),
            None => return Err(meta.error("not a serde attribute")),
        };
        let reason = match key.as_str() {
            "rename" => {
                self.rename = Some(both_ways(meta)?.value());
                return Ok(());
            }
            "rename_all" => {
                self.rename_all = Some(Rule::parse(&both_ways(meta)?)?);
                return Ok(());
            }
            "rename_all_fields" => {
                self.rename_all_fields = Some(Rule::parse(&both_ways(meta)?)?);
                return Ok(());
            }
            "tag" => {
                self.tag = Some(text(meta)?);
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
            "from" | "try_from" => {
                self.from = Some((parsed(meta)?, key == "from"));
                return Ok(());
            }
            "into" => {
                self.into = Some(parsed(meta)?);
                return Ok(());
            }
            // A schema is closed, so unknown fields cannot arrive. An `other` variant is written
            // under its own name and nothing else reaches it. The rest is about serde's code.
            "deny_unknown_fields" | "other" | "bound" | "crate" | "expecting" => {
                return skip_value(meta)
            }
            "with" | "serialize_with" | "deserialize_with" => {
                "calls code that only serde can run; convert the field with \
                 `#[hyperfly(via = \"Type\")]`, or add `#[hyperfly(ignore_serde)]` when the code \
                 only changes how the JSON looks"
            }
            "alias" => {
                "is a second name, and the schema has one; add `#[hyperfly(ignore_serde)]` when \
                 no peer writes it any more"
            }
            "content" => "has no form in the schema; use `tag` alone or `untagged`",
            "skip_serializing" | "skip_deserializing" => {
                "holds for one direction only; use `#[hyperfly(skip)]` for a field that never \
                 travels, or `#[hyperfly(ignore_serde)]` for one that always does"
            }
            "borrow" | "remote" | "getter" => "has no counterpart in hyperfly",
            _ => "is not known to hyperfly",
        };
        self.refusals.push(Refusal {
            span: meta.path.span(),
            key,
            reason,
        });
        skip_value(meta)
    }

    fn hyperfly(&mut self, meta: &ParseNestedMeta) -> Result<()> {
        let key = meta.path.get_ident().map(Ident::to_string);
        match key.as_deref() {
            Some("ignore_serde") => self.ignore_serde = true,
            Some("crate") => self.krate = Some(parsed(meta)?),
            Some("bound") => {
                let text = text(meta)?;
                self.bound = Some(syn::parse_str(&format!("where {}", text.value())).map_err(
                    |error| Error::new(text.span(), format!("not a list of bounds: {error}")),
                )?);
            }
            Some("via") => self.via = Some(parsed(meta)?),
            Some("null_if_not_finite") => self.finite = true,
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
                    "expected `skip`, `only`, `via`, `null_if_not_finite`, `ignore_serde`, \
                     `blank`, `bound` or `crate`",
                ))
            }
        }
        Ok(())
    }

    /// Reports the first serde attribute the schema cannot express, unless the item says that it
    /// does not matter.
    pub fn check(&self, item: &str) -> Result<()> {
        let Some(refusal) = self.refusals.first() else {
            return Ok(());
        };
        let Refusal { span, key, reason } = refusal;
        let code = matches!(key.as_str(), "with" | "serialize_with" | "deserialize_with");
        if self.ignore_serde || (code && self.via.is_some()) {
            return Ok(());
        }
        Err(Error::new(
            *span,
            format!("serde attribute `{key}` on {item} {reason}"),
        ))
    }
}
