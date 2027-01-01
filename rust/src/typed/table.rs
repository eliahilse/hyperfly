//! Field tables: which fields of a struct travel, in wire order, computed while the program is
//! built. Names take part only here and in the schema, so a program that never asks for the
//! schema does not carry them.

/// An entry whose field may be absent; it has a bit in the presence bitmap.
pub const OPTIONAL: u16 = 1 << 15;
/// An entry whose field may be null; it has a bit in the null bitmap.
pub const NULLABLE: u16 = 1 << 14;
/// An entry whose field must be told about a null, because its blank value means something else.
pub const ON_NULL: u16 = 1 << 13;
/// An optional entry whose field cannot do without a value: the writer leaves it out, and the type
/// does not say what it reads as then.
pub const NEEDED: u16 = 1 << 12;
/// The bits of an entry that number the field for [`ReadFields::read_at`](super::ReadFields::read_at).
pub const INDEX: u16 = NEEDED - 1;

/// The travelling fields of one struct.
pub struct Table {
    /// Flags and index of each field, in wire order.
    pub(crate) entries: &'static [u16],
    pub(crate) optional: usize,
    pub(crate) nullable: usize,
    /// How many indexes the struct uses, those of flattened structs included.
    pub(crate) span: usize,
}

/// One declared member of a struct.
pub enum Part {
    /// A field that travels, with its flags.
    Field(&'static str, u16),
    /// A field serde reads under this name although it does not travel. It still hides a
    /// flattened field of the same name, because serde would never fill that one.
    Hidden(&'static str),
    /// A flattened struct: the names of its travelling fields and their table.
    Flat(&'static [&'static str], &'static Table),
}

impl Part {
    /// The name the struct itself has a field of.
    pub(super) const fn own(&self) -> Option<&'static str> {
        match self {
            Part::Field(name, _) | Part::Hidden(name) => Some(name),
            Part::Flat(..) => None,
        }
    }
}

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `names` holds `name`.
pub const fn holds(names: &[&str], name: &str) -> bool {
    let mut i = 0;
    while i < names.len() {
        if same(names[i], name) {
            return true;
        }
        i += 1;
    }
    false
}

/// Whether the struct itself has a field of this name, wherever it stands. serde fills that one
/// and leaves a flattened field of the same name empty.
pub(super) const fn taken(parts: &[Part], name: &str) -> bool {
    let mut i = 0;
    while i < parts.len() {
        if let Some(own) = parts[i].own() {
            if same(own, name) {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Whether two flattened structs have a free name in common. Which of them serde fills depends on
/// what else is flattened inside them, so there is nothing to agree on.
const fn shared(parts: &[Part]) -> bool {
    let mut i = 0;
    while i < parts.len() {
        if let Part::Flat(names, _) = &parts[i] {
            let mut k = 0;
            while k < names.len() {
                let mut j = 0;
                while j < i && !taken(parts, names[k]) {
                    if let Part::Flat(before, _) = &parts[j] {
                        if holds(before, names[k]) {
                            return true;
                        }
                    }
                    j += 1;
                }
                k += 1;
            }
        }
        i += 1;
    }
    false
}

/// The number of travelling fields.
pub const fn count(parts: &[Part]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < parts.len() {
        match &parts[i] {
            Part::Field(..) => n += 1,
            Part::Hidden(_) => {}
            Part::Flat(names, _) => {
                let mut k = 0;
                while k < names.len() {
                    if !taken(parts, names[k]) {
                        n += 1;
                    }
                    k += 1;
                }
            }
        }
        i += 1;
    }
    n
}

/// The names of the travelling fields, in wire order.
pub const fn names<const N: usize>(parts: &[Part]) -> [&'static str; N] {
    let mut out = [""; N];
    let (mut n, mut i) = (0, 0);
    while i < parts.len() {
        match &parts[i] {
            Part::Field(name, _) => {
                out[n] = name;
                n += 1;
            }
            Part::Hidden(_) => {}
            Part::Flat(names, _) => {
                let mut k = 0;
                while k < names.len() {
                    if !taken(parts, names[k]) {
                        out[n] = names[k];
                        n += 1;
                    }
                    k += 1;
                }
            }
        }
        i += 1;
    }
    out
}

/// The entries of the travelling fields. Indexes count the fields of the struct first, then the
/// index range of each flattened struct.
pub const fn entries<const N: usize>(parts: &[Part]) -> [u16; N] {
    let mut out = [0; N];
    let mut base = own(parts);
    let (mut n, mut i, mut field) = (0, 0, 0);
    while i < parts.len() {
        match &parts[i] {
            Part::Field(_, flags) => {
                out[n] = field | *flags;
                field += 1;
                n += 1;
            }
            Part::Hidden(_) => {}
            Part::Flat(names, table) => {
                let mut k = 0;
                while k < names.len() {
                    if !taken(parts, names[k]) {
                        out[n] = table.entries[k] + base as u16;
                        n += 1;
                    }
                    k += 1;
                }
                base += table.span;
            }
        }
        i += 1;
    }
    out
}

const fn own(parts: &[Part]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < parts.len() {
        if let Part::Field(..) = &parts[i] {
            n += 1;
        }
        i += 1;
    }
    n
}

impl Table {
    /// The table of `parts`, whose [`entries`] are given.
    pub const fn new(entries: &'static [u16], parts: &[Part]) -> Table {
        let mut span = own(parts);
        let (mut optional, mut nullable, mut i) = (0, 0, 0);
        while i < parts.len() {
            if let Part::Flat(_, table) = &parts[i] {
                span += table.span;
            }
            i += 1;
        }
        assert!(span <= INDEX as usize, "a struct has more than 4095 fields");
        assert!(
            !shared(parts),
            "two flattened structs have a field of the same name; leave one out with `#[hyperfly(only(…))]`"
        );
        i = 0;
        while i < entries.len() {
            optional += (entries[i] & OPTIONAL != 0) as usize;
            nullable += (entries[i] & NULLABLE != 0) as usize;
            i += 1;
        }
        Table {
            entries,
            optional,
            nullable,
            span,
        }
    }

    /// The table of a struct without fields.
    pub const EMPTY: &'static Table = &Table::new(&[], &[]);

    /// The table of a struct with one field, which is required.
    pub const ONE: &'static Table = &Table::new(&[0], &[Part::Field("", 0)]);
}
