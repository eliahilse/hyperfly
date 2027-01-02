//! What the attributes of a type say. `#[json(...)]` takes the same words as `#[serde(...)]` and wins
//! over it, so a type can name our functions while serde still reads and writes it with its own.

use proc_macro2::Span;
use syn::meta::ParseNestedMeta;
use syn::parse::Parse;
use syn::spanned::Spanned;
use syn::{token, Attribute, Error, ExprPath, Ident, LitStr, Path, Result, Token, Type};

use crate::attrs::Rule;

/// Which of the two derives asks.
#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Write,
    Read,
}

/// Where a value that the text does not have comes from.
#[derive(Clone)]
pub enum Source {
    Default,
    Path(ExprPath),
}

#[derive(Default)]
pub struct Container {
    pub rename_all: Option<Rule>,
    pub rename_all_fields: Option<Rule>,
    pub default: Option<Source>,
    pub closed: bool,
    pub transparent: bool,
    pub tag: Option<LitStr>,
    pub content: Option<LitStr>,
    pub untagged: bool,
    /// Reads the name of a variant and nothing else.
    pub identifier: bool,
    pub from: Option<Type>,
    pub try_from: Option<Type>,
    pub into: Option<Type>,
    /// Where hyperfly_core is.
    pub krate: Option<Path>,
    /// The type that this one only describes.
    pub remote: Option<Path>,
}

#[derive(Default)]
pub struct Variant {
    pub rename: Option<LitStr>,
    pub aliases: Vec<LitStr>,
    pub rename_all: Option<Rule>,
    pub other: bool,
    pub skip_writing: bool,
    pub skip_reading: bool,
}

#[derive(Default)]
pub struct Field {
    pub rename: Option<LitStr>,
    pub aliases: Vec<LitStr>,
    pub default: Option<Source>,
    pub skip_writing: bool,
    pub skip_reading: bool,
    pub omit: Option<ExprPath>,
    pub write: Option<ExprPath>,
    pub read: Option<ExprPath>,
    pub flatten: bool,
    /// A value that does not fit counts as not there.
    pub or_missing: bool,
    /// Only a field that is not there is `None`, and null is a value of the type inside.
    pub keep_null: bool,
    /// An `Option` that has to be there.
    pub required: bool,
}

/// One word of an attribute, with what stands behind it.
struct Word<'a> {
    meta: ParseNestedMeta<'a>,
    name: String,
    /// What an attribute that counts for more has said already.
    said: &'a [String],
    /// Whether it stands in `#[json(...)]`.
    ours: bool,
    way: Way,
}

impl Word<'_> {
    fn error(&self, what: &str) -> Error {
        self.meta.error(format!("`{}`: {what}", self.name))
    }

    fn flag(&self, slot: &mut bool) -> Result<()> {
        if !self.meta.input.is_empty() && !self.meta.input.peek(Token![,]) {
            return Err(self.error("stands alone"));
        }
        *slot = true;
        Ok(())
    }

    fn text(&self) -> Result<LitStr> {
        plain(self.meta.value()?.parse()?)
    }

    /// One text, or `(serialize = "...", deserialize = "...")` with one for each way.
    fn for_way(&self) -> Result<Option<LitStr>> {
        let mut text = None;
        if !self.meta.input.peek(token::Paren) {
            return self.text().map(Some);
        }
        self.meta.parse_nested_meta(|meta| {
            let way = match meta.path.get_ident().map(Ident::to_string).as_deref() {
                Some("serialize") => Way::Write,
                Some("deserialize") => Way::Read,
                _ => return Err(meta.error("a name goes by `serialize` or `deserialize`")),
            };
            let said = plain(meta.value()?.parse()?)?;
            if way == self.way {
                self.put(&mut text, said)?;
            }
            Ok(())
        })?;
        Ok(text)
    }

    fn rename(&self, slot: &mut Option<LitStr>) -> Result<()> {
        match self.for_way()? {
            Some(name) => self.put(slot, name),
            None => Ok(()),
        }
    }

    fn path(&self) -> Result<ExprPath> {
        self.quoted()
    }

    fn quoted<T: Parse>(&self) -> Result<T> {
        self.meta.value()?.parse::<LitStr>()?.parse()
    }

    /// `with` names a module or a type that has both functions.
    fn both(&self) -> Result<(ExprPath, ExprPath)> {
        let path = self.path()?;
        let of = |name| {
            let mut path = path.clone();
            let name = Ident::new(name, path.span());
            path.path.segments.push(name.into());
            path
        };
        Ok((of("write_json"), of("read_json")))
    }

    fn case(&self, slot: &mut Option<Rule>) -> Result<()> {
        let Some(text) = self.for_way()? else {
            return Ok(());
        };
        self.put(slot, Rule::parse(&text)?)
    }

    fn source(&self) -> Result<Source> {
        if self.meta.input.peek(Token![=]) {
            self.path().map(Source::Path)
        } else {
            Ok(Source::Default)
        }
    }

    fn put<T>(&self, slot: &mut Option<T>, value: T) -> Result<()> {
        self.put_as(&self.name, slot, value)
    }

    fn put_as<T>(&self, name: &str, slot: &mut Option<T>, value: T) -> Result<()> {
        if self.said.iter().any(|said| said == name) {
            return Ok(());
        }
        if slot.replace(value).is_some() {
            return Err(self.error("said twice"));
        }
        Ok(())
    }
}

fn plain(text: LitStr) -> Result<LitStr> {
    let value = text.value();
    if value.chars().any(|c| c < ' ' || matches!(c, '"' | '\\')) {
        let why = "names with escapes are not known here";
        return Err(Error::new(text.span(), why));
    }
    Ok(text)
}

/// Hands every word to `take`, which says whether it knows it.
fn words(
    attrs: &[Attribute],
    way: Way,
    mut take: impl FnMut(&Word<'_>) -> Result<bool>,
) -> Result<()> {
    let mut said = Vec::new();
    for ours in [true, false] {
        let mut heard = Vec::new();
        for attr in attrs {
            if !attr.path().is_ident(if ours { "json" } else { "serde" }) {
                continue;
            }
            attr.parse_nested_meta(|meta| {
                let name = match meta.path.get_ident() {
                    Some(name) => name.to_string(),
                    None => return Err(meta.error("this attribute is not known here")),
                };
                let word = Word {
                    meta,
                    name,
                    said: &said,
                    ours,
                    way,
                };
                if !take(&word)? {
                    return Err(word.error("this attribute is not known here"));
                }
                heard.push(word.name);
                Ok(())
            })?;
        }
        if heard.iter().any(|name| name == "with") {
            heard.extend(["serialize_with", "deserialize_with"].map(str::to_owned));
        }
        // these say how the field is read, in place of the function that serde needs for it
        let reads = ["or_missing", "keep_null", "required"];
        if heard.iter().any(|name| reads.contains(&name.as_str())) {
            heard.push("deserialize_with".to_owned());
        }
        said.extend(heard);
    }
    Ok(())
}

impl Container {
    pub fn read(attrs: &[Attribute], way: Way) -> Result<Self> {
        let mut all = Self::default();
        words(attrs, way, |word| {
            match word.name.as_str() {
                "rename_all" => word.case(&mut all.rename_all)?,
                "rename_all_fields" => word.case(&mut all.rename_all_fields)?,
                "default" => word.put(&mut all.default, word.source()?)?,
                "deny_unknown_fields" => word.flag(&mut all.closed)?,
                "transparent" => word.flag(&mut all.transparent)?,
                "tag" => word.put(&mut all.tag, word.text()?)?,
                "content" => word.put(&mut all.content, word.text()?)?,
                "untagged" => word.flag(&mut all.untagged)?,
                "variant_identifier" => word.flag(&mut all.identifier)?,
                "from" => word.put(&mut all.from, word.quoted()?)?,
                "try_from" => word.put(&mut all.try_from, word.quoted()?)?,
                "into" => word.put(&mut all.into, word.quoted()?)?,
                "crate" if word.ours => word.put(&mut all.krate, word.quoted()?)?,
                // where serde is
                "crate" => drop(word.text()?),
                "remote" => word.put(&mut all.remote, word.quoted()?)?,
                // the name of a type stands nowhere in JSON
                "rename" => drop(word.for_way()?),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(all)
    }
}

impl Variant {
    pub fn read(attrs: &[Attribute], way: Way) -> Result<Self> {
        let mut all = Self::default();
        words(attrs, way, |word| {
            match word.name.as_str() {
                "rename" => word.rename(&mut all.rename)?,
                "alias" => all.aliases.push(word.text()?),
                "rename_all" => word.case(&mut all.rename_all)?,
                "other" => word.flag(&mut all.other)?,
                "skip" => {
                    word.flag(&mut all.skip_writing)?;
                    all.skip_reading = true;
                }
                "skip_serializing" => word.flag(&mut all.skip_writing)?,
                "skip_deserializing" => word.flag(&mut all.skip_reading)?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(all)
    }
}

impl Field {
    /// The function that reads or writes the field in place of its type.
    pub fn function(&self, way: Way) -> Option<&ExprPath> {
        match way {
            Way::Write => self.write.as_ref(),
            Way::Read => self.read.as_ref(),
        }
    }

    pub fn read(attrs: &[Attribute], way: Way) -> Result<Self> {
        let mut all = Self::default();
        words(attrs, way, |word| {
            match word.name.as_str() {
                "rename" => word.rename(&mut all.rename)?,
                "alias" => all.aliases.push(word.text()?),
                "default" => word.put(&mut all.default, word.source()?)?,
                "skip" => {
                    word.flag(&mut all.skip_writing)?;
                    all.skip_reading = true;
                }
                "skip_serializing" => word.flag(&mut all.skip_writing)?,
                "skip_deserializing" => word.flag(&mut all.skip_reading)?,
                "skip_serializing_if" => word.put(&mut all.omit, word.path()?)?,
                "serialize_with" => word.put(&mut all.write, word.path()?)?,
                "deserialize_with" => word.put(&mut all.read, word.path()?)?,
                "with" => {
                    let (write, read) = word.both()?;
                    word.put_as("serialize_with", &mut all.write, write)?;
                    word.put_as("deserialize_with", &mut all.read, read)?;
                }
                "flatten" => word.flag(&mut all.flatten)?,
                "or_missing" if word.ours => word.flag(&mut all.or_missing)?,
                "keep_null" if word.ours => word.flag(&mut all.keep_null)?,
                "required" if word.ours => word.flag(&mut all.required)?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(all)
    }
}

pub fn name(rename: Option<&LitStr>, own: &Ident, rule: impl FnOnce(&str) -> String) -> String {
    match rename {
        Some(name) => name.value(),
        None => rule(own.to_string().trim_start_matches("r#")),
    }
}

pub fn refuse<T>(span: Span, what: &str) -> Result<T> {
    Err(Error::new(span, what))
}
