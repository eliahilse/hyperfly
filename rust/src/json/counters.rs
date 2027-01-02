//! What the tests count, to see that nothing is looked at again and again.

use std::cell::Cell;

thread_local! {
    /// How often a value was looked at without being read.
    pub static CHECKS: Cell<usize> = const { Cell::new(0) };
    /// How many of them were kept in mind at most.
    pub static NOTES: Cell<usize> = const { Cell::new(0) };
    /// How often the name of a field was read letter by letter.
    pub static NAMES: Cell<usize> = const { Cell::new(0) };
}
