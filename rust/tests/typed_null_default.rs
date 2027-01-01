#![cfg(all(feature = "derive", feature = "serde_json"))]
//! A null in a field whose serde default is no null: it must arrive as null, as it does through JSON.
//! Where the schema has no null for the field, it is refused instead of arriving as the default.

mod typed;

use hyperfly_core::typed::{Encode, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Field, Limits, Node};
use serde::{Deserialize, Serialize};
use std::fmt::Debug;

trait Both: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + Debug {}
impl<T: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + Debug> Both for T {}

/// What serde makes of its own JSON.
fn json<T: Both>(value: &T) -> T {
    serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
}

/// What arrives, if the value can be sent.
fn message<T: Both>(value: &T) -> Result<T, ErrorCode> {
    let codec = TypedCodec::<T>::new(Limits::default()).unwrap();
    let bytes = codec.encode(value).map_err(|error| error.code())?;
    Ok(codec.decode(&bytes).unwrap())
}

fn arrives<T: Both>(value: T) {
    assert_eq!(message(&value).as_ref(), Ok(&value));
    assert_eq!(json(&value), value);
}

/// Null, or a number. Its default is a number.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Three(Option<u8>);

impl Default for Three {
    fn default() -> Self {
        Three(Some(3))
    }
}

/// The same with the default that most types have.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Plain(Option<u8>);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(transparent)]
struct Clear {
    value: Option<u8>,
}

impl Default for Clear {
    fn default() -> Self {
        Clear { value: Some(4) }
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Twice(Three);

impl Default for Twice {
    fn default() -> Self {
        Twice(Three(Some(5)))
    }
}

type Alias = Option<u8>;

fn six() -> Three {
    Three(Some(6))
}

fn is_three(value: &Three) -> bool {
    value.0 == Some(3)
}

fn is_none(value: &Three) -> bool {
    value.0.is_none()
}

fn never<T>(_: &T) -> bool {
    false
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Fields<T: Default> {
    #[serde(default)]
    newtype: Three,
    #[serde(default)]
    plain: Plain,
    #[serde(default)]
    clear: Clear,
    #[serde(default)]
    boxed: Box<Three>,
    #[serde(default)]
    twice: Twice,
    #[serde(default)]
    generic: T,
    #[serde(default)]
    alias: Alias,
    #[serde(default)]
    option: Option<u8>,
    #[serde(default)]
    number: f64,
    #[serde(default = "six")]
    path: Three,
    none: Three,
    #[serde(default = "six", skip_serializing_if = "is_three")]
    skipped_path: Three,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skipped_option: Option<u8>,
    #[serde(default, skip_serializing_if = "never")]
    skipped_plain: Plain,
    #[serde(default, skip_serializing_if = "never")]
    skipped_alias: Alias,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(default)]
struct Whole {
    option: Option<u8>,
    newtype: Three,
}

impl Default for Whole {
    fn default() -> Self {
        Whole {
            option: Some(7),
            newtype: Three(Some(8)),
        }
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "t")]
enum Tagged {
    Own {
        #[serde(default)]
        value: Three,
        #[serde(default)]
        flag: bool,
    },
    Held(One),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "t", content = "c")]
enum Content {
    Own {
        #[serde(default)]
        value: Three,
    },
    Held(Three),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct One {
    #[serde(default)]
    value: Three,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Flat {
    before: u8,
    #[serde(flatten)]
    one: One,
}

/// A generator of test data that always runs the same.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
    /// Null, a default of one of the types, or another number.
    fn option(&mut self) -> Option<u8> {
        self.below(10).checked_sub(3).map(|number| number as u8 + 2)
    }
    fn three(&mut self) -> Three {
        Three(self.option())
    }
    fn fields<T: Default>(&mut self, generic: fn(&mut Random) -> T) -> Fields<T> {
        Fields {
            newtype: self.three(),
            plain: Plain(self.option()),
            clear: Clear {
                value: self.option(),
            },
            boxed: Box::new(self.three()),
            twice: Twice(self.three()),
            generic: generic(self),
            alias: self.option(),
            option: self.option(),
            number: self.below(3) as f64,
            path: self.three(),
            none: self.three(),
            skipped_path: self.three(),
            skipped_option: self.option(),
            skipped_plain: Plain(self.option()),
            skipped_alias: self.option(),
        }
    }
}

#[test]
fn a_null_is_no_default() {
    let null = || Three(None);
    arrives(One { value: null() });
    arrives(Flat {
        before: 1,
        one: One { value: null() },
    });
    arrives(Tagged::Own {
        value: null(),
        flag: true,
    });
    arrives(Tagged::Held(One { value: null() }));
    arrives(Content::Own { value: null() });
    arrives(Content::Held(null()));
    arrives(Whole {
        option: None,
        newtype: null(),
    });
    arrives(vec![Some(One { value: null() }), None]);
}

#[test]
fn what_arrives_is_what_json_gives() {
    fn same<T: Both>(value: &T) {
        assert_eq!(message(value), Ok(json(value)), "{value:?}");
    }
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..3_000 {
        // `skipped_path` is left out when it is 3 and then reads as 6, here and there.
        same(&random.fields(Random::three));
        same(&random.fields(Random::option));
        same(&random.fields(|random| random.below(9) as u8));
        same(&random.fields(|random| Box::new(Twice(random.three()))));
        same(&Flat {
            before: 1,
            one: One {
                value: random.three(),
            },
        });
        same(&vec![
            Tagged::Own {
                value: random.three(),
                flag: random.below(2) == 1,
            },
            Tagged::Held(One {
                value: random.three(),
            }),
        ]);
        same(&Whole {
            option: random.option(),
            newtype: random.three(),
        });
    }
}

/// A missing `value` is the default, and the predicate keeps null.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Skips<T: Default> {
    #[serde(default, skip_serializing_if = "is_three")]
    value: Three,
    #[serde(default, skip_serializing_if = "never")]
    generic: T,
}

#[test]
fn a_null_without_a_place_is_refused() {
    let skips = |value, generic| Skips {
        value: Three(value),
        generic: Three(generic),
    };
    arrives(skips(Some(3), Some(1)));
    arrives(skips(Some(1), Some(3)));
    for lost in [
        skips(None, Some(1)),
        skips(Some(1), None),
        skips(Some(3), None),
    ] {
        assert_eq!(json(&lost), lost);
        assert_eq!(message(&lost), Err(ErrorCode::Type));
    }
    // A type whose default is null loses nothing, and neither do the others.
    let plain = Skips {
        value: Three(Some(1)),
        generic: Plain(None),
    };
    arrives(plain);
    arrives(Skips {
        value: Three(Some(1)),
        generic: 0.0,
    });
    // In a variant, and behind a pointer.
    #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
    #[serde(tag = "t")]
    enum Kind {
        Boxed {
            #[serde(default, skip_serializing_if = "never")]
            value: Box<Three>,
        },
    }
    let boxed = |value| Kind::Boxed {
        value: Box::new(Three(value)),
    };
    arrives(boxed(Some(1)));
    assert_eq!(message(&boxed(None)), Err(ErrorCode::Type));
}

/// A type of one's own that is called `Option` and has another default.
mod own {
    use super::never;
    use hyperfly_core::typed::Typed;
    use serde::{Deserialize, Serialize};

    #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
    pub struct Option<T>(pub std::option::Option<T>);

    impl Default for Option<u8> {
        fn default() -> Self {
            Option(Some(3))
        }
    }

    #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
    pub struct Defaults {
        #[serde(default)]
        pub value: Option<u8>,
    }

    #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
    pub struct Skips {
        #[serde(default, skip_serializing_if = "never")]
        pub value: Option<u8>,
    }
}

#[test]
fn a_type_that_is_called_option_need_not_be_one() {
    for value in [None, Some(1), Some(3)] {
        arrives(own::Defaults {
            value: own::Option(value),
        });
    }
    arrives(own::Skips {
        value: own::Option(Some(1)),
    });
    let value = own::Option(None);
    assert_eq!(message(&own::Skips { value }), Err(ErrorCode::Type));
}

#[test]
fn what_serde_loses_stays_lost() {
    #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
    struct LeavesNullOut {
        #[serde(default, skip_serializing_if = "is_none")]
        value: Three,
    }
    let lost = LeavesNullOut { value: Three(None) };
    assert_eq!(json(&lost).value, Three(Some(3)));
    assert_eq!(message(&lost), Ok(json(&lost)));
}

#[test]
fn the_schema_has_no_new_null() {
    let flags = |node: Node| match node {
        Node::Struct(fields) => fields
            .iter()
            .map(|field: &Field| (field.optional, field.nullable))
            .collect::<Vec<_>>(),
        _ => panic!("a struct"),
    };
    let fields = flags(TypedCodec::<Fields<Three>>::schema());
    let always = (true, true);
    let mut expected = vec![always; 15];
    expected[8] = (true, false); // `number`
    expected[12..].fill((true, false)); // what a predicate leaves out, without a path
    assert_eq!(fields, expected);
    assert_eq!(
        flags(TypedCodec::<Skips<Three>>::schema()),
        [(true, false); 2]
    );
}

/// A type that is only written may have a parameter that no one knows a default of.
#[test]
fn a_type_that_is_only_written_needs_no_default() {
    #[derive(Encode, Serialize)]
    struct Written<'a, T> {
        #[serde(default, skip_serializing_if = "is_three")]
        value: &'a Three,
        #[serde(default, skip_serializing_if = "never")]
        own: Three,
        #[serde(default, skip_serializing_if = "never")]
        generic: T,
    }
    /// It has no `Default`.
    #[derive(Encode, Serialize)]
    struct Bare(Option<u8>);

    fn code<T: Encode>(value: &Written<T>) -> Option<ErrorCode> {
        let codec = TypedCodec::<Written<T>>::new(Limits::default()).unwrap();
        codec.encode(value).err().map(|error| error.code())
    }
    let (one, null) = (Three(Some(1)), Three(None));
    let written = |value, own, generic| Written {
        value,
        own: Three(own),
        generic: Bare(generic),
    };
    assert_eq!(code(&written(&one, Some(1), Some(1))), None);
    assert_eq!(code(&written(&one, None, Some(1))), Some(ErrorCode::Type));
    // Nobody can say for a reference and for the parameter, so these pass as before.
    assert_eq!(code(&written(&null, Some(1), Some(1))), None);
    assert_eq!(code(&written(&one, Some(1), None)), None);
}
