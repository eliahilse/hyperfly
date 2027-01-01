//! The strings of a message that is being written, each of them once, and how they are found again.

use crate::text::utf16_len;

/// How many strings are compared one by one before a table pays for itself.
const FEW: usize = 8;

/// How many slots a lookup may pass on average. Of strings that are not made to share slots it
/// passes one or two.
const CREDIT: usize = 8;
/// How many slots lookups may pass beyond that before the tree takes over.
const PATIENCE: usize = 1000;

/// The strings of a body: their text, one after the other, and where each one ends in it. A
/// message with few strings needs one allocation here, for the text.
pub(super) struct Strings {
    pub(super) text: Vec<u8>,
    pub(super) count: usize,
    /// The ends of the first strings.
    few: [usize; FEW],
    /// The ends of all strings, once there are more. The first ones may still be missing here and
    /// in what follows: they come with the next string that is not one of the first.
    ends: Vec<usize>,
    /// The hashes of the strings in the table, so that one that grows does not go through the text
    /// again.
    hashes: Vec<u32>,
    /// An open-addressed table of string numbers plus one, a power of two in size.
    slots: Vec<u32>,
    /// How many slots may still be passed. Comparing with a string that turns out to be another one
    /// counts for as many as it has words, and every lookup adds as much for itself. So whatever
    /// the strings are, all lookups together take time in proportion to their length. Without
    /// patience the tree finds the strings.
    patience: usize,
    tree: Tree,
}

#[cfg(test)]
thread_local! {
    /// How many slots, nodes and words of strings lookups of this thread have looked at.
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts some of `STEPS` in tests.
#[inline(always)]
fn step(_count: usize) {
    #[cfg(test)]
    STEPS.with(|steps| steps.set(steps.get() + _count));
}

/// The eight bytes at the front of a text, as a number, and the text behind them.
#[inline(always)]
fn word(text: &[u8]) -> Option<(u64, &[u8])> {
    let (word, rest) = text.split_first_chunk()?;
    Some((u64::from_le_bytes(*word), rest))
}

/// The bytes of a text of less than eight, as a number that no other text of its length has.
#[inline(always)]
fn tail(text: &[u8]) -> u64 {
    match (text.first_chunk(), text.last_chunk()) {
        (Some(first), Some(last)) => {
            u64::from(u32::from_le_bytes(*first)) << 32 | u64::from(u32::from_le_bytes(*last))
        }
        _ => text
            .iter()
            .fold(0, |word, byte| word << 8 | u64::from(*byte)),
    }
}

/// Whether two texts are equal. Most strings are a few words long, for which comparing those costs
/// less than a call: the `memcmp` of WebAssembly goes byte by byte.
#[inline(always)]
fn same(mut a: &[u8], mut b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    while let (Some((left, a_rest)), Some((right, b_rest))) = (word(a), word(b)) {
        step(1);
        if left != right {
            return false;
        }
        (a, b) = (a_rest, b_rest);
    }
    tail(a) == tail(b)
}

const ODD: u64 = 0x9e37_79b9_7f4a_7c15;
const SEED: u64 = 0xcbf2_9ce4_8422_2325;

#[inline(always)]
fn mix(hash: u64, word: u64) -> u64 {
    let hash = (hash ^ word).wrapping_mul(ODD);
    hash ^ hash >> 32
}

fn hash(mut text: &[u8]) -> u32 {
    let mut hash = SEED;
    while let Some((word, rest)) = word(text) {
        step(1);
        hash = mix(hash, word);
        text = rest;
    }
    // A product carries a difference upwards only, so the slot comes from its upper half.
    (mix(hash, tail(text)).wrapping_mul(ODD) >> 32) as u32
}

/// The string `number` of those that lie one after the other in `text` and end at `ends`.
#[inline(never)]
fn string<'a>(text: &'a [u8], ends: &[usize], number: usize) -> &'a [u8] {
    let start = number.checked_sub(1).and_then(|before| ends.get(before));
    ends.get(number)
        .and_then(|end| text.get(*start.unwrap_or(&0)..*end))
        .unwrap_or_default()
}

impl Strings {
    pub(super) const fn new() -> Strings {
        Strings {
            text: Vec::new(),
            count: 0,
            few: [0; FEW],
            ends: Vec::new(),
            hashes: Vec::new(),
            slots: Vec::new(),
            patience: PATIENCE,
            tree: Tree::new(),
        }
    }

    /// The first slot for a hash that is free or holds the number that `is` asks for.
    #[inline(always)]
    fn slot(&self, hash: u32, mut is: impl FnMut(usize) -> bool) -> usize {
        let mask = self.slots.len() - 1;
        let mut at = hash as usize & mask;
        for passed in 0.. {
            step(1);
            debug_assert!(passed <= mask, "no slot of the table is free");
            match self.slots.get(at) {
                Some(&number) if number != 0 && !is(number as usize - 1) => at = (at + 1) & mask,
                _ => break,
            }
        }
        at
    }

    /// Makes a table with room for as many strings again as there are.
    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        // A mask takes a power of two.
        self.slots = vec![0; (self.count * 4).next_power_of_two()];
        let mut passed = 0;
        for number in 0..self.hashes.len() {
            // No two of them are equal.
            let at = self.slot(self.hashes[number], |_| {
                passed += 1;
                false
            });
            self.slots[at] = number as u32 + 1;
        }
        self.patience = self.patience.saturating_sub(passed);
    }

    /// Puts the first strings into the table that are not there.
    #[cold]
    #[inline(never)]
    fn catch_up(&mut self) {
        for number in self.hashes.len()..self.count {
            let hash = hash(string(&self.text, &self.ends, number));
            self.hashes.push(hash);
            if !self.slots.is_empty() {
                let at = self.slot(hash, |_| false);
                self.slots[at] = number as u32 + 1;
            }
        }
    }

    /// Looks `text` up in the table, or takes a slot for it.
    #[inline(always)]
    fn tabled(&mut self, text: &[u8]) -> Option<usize> {
        if self.hashes.len() < self.count {
            self.catch_up();
        }
        if self.count * 2 >= self.slots.len() {
            self.grow();
        }
        let hash = hash(text);
        let (words, mut cost) = (text.len() / 8, 0usize);
        let at = self.slot(hash, |number| {
            let mut passed = 1;
            if self.hashes.get(number) == Some(&hash) {
                let other = string(&self.text, &self.ends, number);
                if same(other, text) {
                    return true;
                }
                if other.len() == text.len() {
                    passed += words;
                }
            }
            cost = cost.saturating_add(passed);
            false
        });
        let credit = self.patience.saturating_add(CREDIT + words);
        self.patience = credit.saturating_sub(cost);
        if let Some(known) = (self.slots[at] as usize).checked_sub(1) {
            return Some(known);
        }
        self.slots[at] = self.count as u32 + 1;
        self.hashes.push(hash);
        None
    }

    /// Looks `text` up in the tree, or puts it there, behind all strings that are not there yet.
    #[cold]
    #[inline(never)]
    fn planted(&mut self, text: &[u8]) -> Option<usize> {
        self.hashes = Vec::new();
        self.slots = Vec::new();
        for number in self.tree.len()..self.count {
            let text = string(&self.text, &self.ends, number);
            self.tree.known(text, &self.text, &self.ends);
        }
        self.tree.known(text, &self.text, &self.ends)
    }

    /// The number of `text` among the strings, or `None` after adding it to them.
    fn known(&mut self, text: &[u8]) -> Option<usize> {
        let count = self.count;
        let end = self.text.len() + text.len();
        if count < FEW {
            let mut few = 0..count;
            let known = few.find(|number| same(string(&self.text, &self.few, *number), text));
            if known.is_some() {
                return known;
            }
            self.few[count] = end;
        } else {
            if let Some(missing) = self.few.get(self.ends.len()..) {
                self.ends.extend_from_slice(missing);
            }
            let known = match self.patience {
                0 => self.planted(text),
                _ => self.tabled(text),
            };
            if known.is_some() {
                return known;
            }
            self.ends.push(end);
        }
        self.count += 1;
        self.text.extend_from_slice(text);
        None
    }

    /// The reference to `text`, which joins the strings when it is new.
    pub(super) fn reference(&mut self, text: &str) -> u64 {
        match self.known(text.as_bytes()) {
            Some(number) => number as u64 * 2 + 1,
            None => utf16_len(text) as u64 * 2,
        }
    }

    /// How many strings there are and how long their text is, for [`Self::undo`].
    pub(super) fn mark(&self) -> [usize; 2] {
        [self.count, self.text.len()]
    }

    /// Takes back the strings that came since [`Self::mark`], and keeps what is known of all others:
    /// a document can have as many of these as strings.
    pub(super) fn undo(&mut self, [count, text]: [usize; 2]) {
        // The last string took the first free slot, and none has looked for one since. Without it
        // the same goes for the one before.
        for number in (count..self.hashes.len()).rev() {
            let at = self.slot(self.hashes[number], |other| other == number);
            self.slots[at] = 0;
        }
        self.hashes.truncate(count);
        self.tree.undo(count);
        self.ends.truncate(count);
        self.count = count;
        self.text.truncate(text);
    }
}

/// A binary tree over the bits of the strings. What it takes to find one depends on its own length
/// and on nothing else.
struct Tree {
    /// Each string after the first has made one node, the one with its number less one.
    nodes: Vec<Node>,
    /// What is at the top, and then two for each node: what is below it with the bit off and on.
    /// That is another node, as twice its number, or a string, as twice its number plus one.
    links: Vec<usize>,
}

/// A place where the strings below it differ for the first time.
struct Node {
    byte: usize,
    /// The place of the bit in [`unit`], counted from the highest one, so that places are in order.
    bit: u32,
    /// The link that leads here.
    from: usize,
}

/// The byte at `at`, with a bit in front that is off behind the end of the text.
#[inline(always)]
fn unit(text: &[u8], at: usize) -> u32 {
    text.get(at)
        .map_or(0, |byte| 1 << 31 | u32::from(*byte) << 23)
}

impl Node {
    /// Whether `text` has the bit.
    #[inline(always)]
    fn side(&self, text: &[u8]) -> usize {
        (unit(text, self.byte) << self.bit >> 31) as usize
    }
}

impl Tree {
    const fn new() -> Tree {
        Tree {
            nodes: Vec::new(),
            links: Vec::new(),
        }
    }

    /// How many strings it has.
    fn len(&self) -> usize {
        self.links.len().div_ceil(2)
    }

    /// The number of `text` among the strings of the tree, which end at `ends` in `all`, or `None`
    /// after adding it to them.
    #[inline(never)]
    fn known(&mut self, text: &[u8], all: &[u8], ends: &[usize]) -> Option<usize> {
        let Some(&top) = self.links.first() else {
            self.links.push(1);
            return None;
        };
        // The bits of the text lead to a string that begins like it for as long as any does.
        let mut link = top;
        let like = loop {
            step(1);
            if link & 1 != 0 {
                break link >> 1;
            }
            let node = &self.nodes[link >> 1];
            if node.byte > text.len() {
                // All strings below go on where this one ends, the one that made the node too.
                break (link >> 1) + 1;
            }
            link = self.links[link + 1 + node.side(text)];
        };
        let other = string(all, ends, like);
        let equal = text.iter().zip(other).take_while(|(a, b)| a == b);
        let byte = equal.count();
        step(byte / 8);
        let differ = unit(text, byte) ^ unit(other, byte);
        if differ == 0 {
            // Both end here.
            return Some(like);
        }
        // The place of the new node is above the first one that tells strings apart further on.
        let (bit, mut from) = (differ.leading_zeros(), 0);
        let below = loop {
            step(1);
            let link = self.links[from];
            match self.nodes.get(link >> 1) {
                Some(node) if link & 1 == 0 && (node.byte, node.bit) < (byte, bit) => {
                    from = link + 1 + node.side(text);
                }
                _ => break link,
            }
        };
        let node = Node { byte, bit, from };
        let mut pair = [below; 2];
        pair[node.side(text)] = self.nodes.len() * 2 + 3;
        self.links[from] = self.nodes.len() * 2;
        self.links.extend(pair);
        self.nodes.push(node);
        None
    }

    /// Takes back all strings after the first `count`.
    fn undo(&mut self, count: usize) {
        while self.nodes.len() >= count.max(1) {
            let Some(node) = self.nodes.pop() else {
                break;
            };
            // Since the string came, everything below its node but itself is as it was before.
            let own = self.nodes.len() * 2 + 3;
            let pair = self.links.split_off(self.nodes.len() * 2 + 1);
            let below = pair.into_iter().find(|link| *link != own);
            self.links[node.from] = below.unwrap_or_default();
        }
        if count == 0 {
            self.links.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_compared_to_the_last_byte() {
        let text: Vec<u8> = (0..40).collect();
        for size in 0..=32 {
            for start in 0..8 {
                let one = &text[start..start + size];
                let mut two = one.to_vec();
                assert!(same(one, &two));
                assert_eq!(hash(one), hash(&two));
                assert!(!same(one, &text[start..=start + size]));
                for at in 0..size {
                    two[at] ^= 0x80;
                    assert!(!same(one, &two), "{at} of {size}");
                    two[at] ^= 0x80;
                }
            }
        }
    }

    /// Any numbers, from a fixed start.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            (self.0 >> 33) as usize % limit
        }
    }

    /// Runs this and says how many steps lookups took.
    fn steps(run: impl FnOnce()) -> usize {
        let before = STEPS.get();
        run();
        STEPS.get() - before
    }

    /// What lookups of these texts may take at most, whatever they are: see [`Strings::patience`]
    /// and, for the tree, two ways down with nine bits for each byte and for the end.
    fn bound<T: AsRef<[u8]>>(texts: &[T]) -> usize {
        let each = |text: &T| 20 * (text.as_ref().len() + 1);
        PATIENCE + texts.iter().map(each).sum::<usize>()
    }

    /// Strings of 16 characters that are made to have the same hash, behind some whole words that
    /// all of them begin with.
    fn sharing_behind(begin: &str, count: usize) -> Vec<String> {
        let words = begin.as_bytes().chunks(8).filter_map(word);
        let begun = words.fold(SEED, |hash, (word, _)| mix(hash, word));
        let second = |first: &str| {
            let first = word(first.as_bytes()).map_or(0, |(word, _)| word);
            let second = mix(begun, first) ^ 0x1234_5678_9abc_def0;
            String::from_utf8(second.to_le_bytes().into()).ok()
        };
        let all = (0..).map(|number| format!("{number:08}"));
        let all = all.filter_map(|first| {
            let second = second(&first).filter(|second| second.is_ascii())?;
            Some([begin, &first, &second].concat())
        });
        all.take(count).collect()
    }

    fn sharing(count: usize) -> Vec<String> {
        sharing_behind("", count)
    }

    /// Strings with different hashes that all begin at the same slot of any table they fill.
    fn crowding(count: usize) -> Vec<String> {
        let strings = sharing(count / 40);
        // What follows 16 bytes is mixed in after them, so equal hashes stay equal behind it.
        let same = (0..).map(|number| format!("{number:x}"));
        let ends = same.filter(|end| hash((strings[0].clone() + end).as_bytes()) & 0xffff == 0);
        let ends: Vec<_> = ends.take(40).collect();
        let all = strings
            .iter()
            .flat_map(|text| ends.iter().map(move |end| text.clone() + end));
        all.collect()
    }

    /// Strings each of which goes on where another one has ended.
    fn growing(count: usize) -> Vec<String> {
        let text = |size: usize| ["x".repeat(size), "x".repeat(size) + "y"];
        (0..count / 2).flat_map(text).collect()
    }

    /// A body with the plainest way to find a string, for a list of them.
    fn plain(texts: &[String]) -> Vec<u8> {
        let uvarint = |body: &mut Vec<u8>, mut value: usize| {
            while value > 0x7f {
                body.push(value as u8 | 0x80);
                value >>= 7;
            }
            body.push(value as u8);
        };
        let (mut numbers, mut block) = (std::collections::HashMap::new(), String::new());
        let mut body = Vec::new();
        uvarint(&mut body, texts.len());
        for text in texts {
            match numbers.get(text) {
                Some(number) => uvarint(&mut body, number * 2 + 1),
                None => {
                    uvarint(&mut body, text.encode_utf16().count() * 2);
                    numbers.insert(text, numbers.len());
                    block += text;
                }
            }
        }
        body.extend(block.as_bytes());
        body.extend((block.len() as u32).to_le_bytes());
        body
    }

    #[test]
    fn strings_that_are_made_to_share_slots_take_no_longer() {
        let codec = crate::typed::TypedCodec::<Vec<String>>::with_fingerprint(
            [0; 16],
            crate::Limits::default(),
        );
        let equal = sharing(20_000);
        assert!(equal
            .iter()
            .all(|text| hash(text.as_bytes()) == hash(equal[0].as_bytes())));
        for (name, texts) in [
            ("equal hashes", equal),
            ("equal slots", crowding(20_000)),
            ("one goes on behind the other", growing(3_000)),
        ] {
            // Each of them again later on, and ordinary ones in between.
            let between = (0..texts.len()).map(|number| format!("w{number}"));
            let mut all: Vec<String> = texts
                .iter()
                .cloned()
                .zip(between)
                .flat_map(|(a, b)| [a, b])
                .collect();
            all.extend(texts.into_iter().rev());
            let mut body = Vec::new();
            let steps = steps(|| body = codec.encode_body(&all).unwrap());
            assert!(
                steps <= bound(&all),
                "{name}: {steps} steps, {} may be",
                bound(&all)
            );
            assert!(body == plain(&all), "{name}");
            assert!(codec.decode_body(&body).unwrap() == all, "{name}");
        }
    }

    #[test]
    fn a_short_string_is_soon_found_below_long_ones() {
        let mut strings = Strings::new();
        // None of them ends where another one goes on.
        for size in 0..3_000 {
            strings.known(("x".repeat(size) + "y").as_bytes());
            strings.patience = 0;
        }
        assert!(strings.tree.nodes.len() >= 2_999);
        let short = ["", "x", "xp", "xxp", "y", "z"];
        for text in short {
            let steps = steps(|| {
                strings.known(text.as_bytes());
            });
            assert!(steps <= bound(&[text]) - PATIENCE, "{text}: {steps} steps");
        }
    }

    #[test]
    fn a_long_string_is_gone_through_once_for_all_tries_behind_it() {
        for tree in [false, true] {
            for before in [0, 1, 5, 7, 8, 9, 20] {
                let long = "x".repeat(80_000);
                let mut all: Vec<String> = (0..before).map(|number| format!("w{number}")).collect();
                all.insert(before / 2, long);
                let tries = (0..2_000).map(|at| {
                    let text = |number| format!("try {at} {number}");
                    (0..12).map(text).collect::<Vec<_>>()
                });
                let mut strings = Strings::new();
                let steps = steps(|| {
                    let put = |strings: &mut Strings, text: &String| {
                        if tree {
                            strings.patience = 0;
                        }
                        strings.known(text.as_bytes());
                    };
                    all.iter().for_each(|text| put(&mut strings, text));
                    let mark = strings.mark();
                    for texts in tries.clone() {
                        texts.iter().for_each(|text| put(&mut strings, text));
                        strings.undo(mark);
                    }
                });
                all.extend(tries.flatten());
                // The long string alone has 10,000 words.
                let bound = bound(&all);
                assert!(
                    steps <= bound,
                    "{before} before: {steps} steps, {bound} may be"
                );
            }
        }
    }

    #[test]
    fn long_strings_do_not_live_on_what_short_ones_have_left() {
        let mut strings = Strings::new();
        let (mut taken, mut words) = (0, 0);
        let mut run = |texts: &[String]| {
            for text in texts {
                words += 1 + text.len() / 8;
                taken += steps(|| {
                    strings.known(text.as_bytes());
                });
            }
        };
        let short: Vec<String> = (0..100).map(|number| format!("w{number}")).collect();
        (0..5_000).for_each(|_| run(&short));
        // Every one of these looks like all the others up to its last words.
        run(&sharing_behind(&"x".repeat(4096), 1_000));
        let bound = PATIENCE + 12 * words;
        assert!(taken <= bound, "{taken} steps, {bound} may be");
    }

    #[test]
    fn ordinary_strings_stay_far_from_the_tree() {
        type Make = fn(usize) -> String;
        let alike: &[(&str, Make)] = &[
            ("short names", |i| format!("w{i}")),
            ("padded", |i| format!("{i:08}")),
            ("colours", |i| format!("#{:06x}", i * 167)),
            ("colours with alpha", |i| format!("{:06x}ff", i * 167)),
            ("blocks", |i| format!("block-{i}")),
            ("equal beginnings", |i| {
                format!("word/document.xml#paragraph-{i}")
            }),
            ("equal endings", |i| {
                format!("{i}-paragraph-of-the-document")
            }),
            ("GUIDs", |i| {
                let x = (i as u128 + 1).wrapping_mul(0x2545_f491_4f6c_dd1d_8a5c_d789_635d_2dff);
                let (a, b, c, d) = (x as u32, x >> 32 & 0xffff, x >> 48 & 0xfff, x >> 60 & 0xfff);
                format!("{{{a:08X}-{b:04X}-4{c:03X}-8{d:03X}-{:012X}}}", x >> 80)
            }),
            ("GUIDs in order", |i| {
                format!("{{{i:08X}-0000-4000-8000-000000000000}}")
            }),
        ];
        for (name, make) in alike {
            let (mut strings, mut least, mut random) = (Strings::new(), PATIENCE, Random(1));
            for number in 0..50_000 {
                strings.known(make(number).as_bytes());
                least = least.min(strings.patience);
                // Most strings of a document have been there before.
                for _ in 0..3 {
                    strings.known(make(random.below(number + 1)).as_bytes());
                    least = least.min(strings.patience);
                }
            }
            assert!(least > PATIENCE * 9 / 10, "{name}: {least} left");
        }
        // Texts that differ in one byte, or in one bit of two bytes, wherever those are.
        for size in 1..=26 {
            for at in 0..size {
                let mut strings = Strings::new();
                for bytes in 0..1u16 << 12 {
                    let mut text = vec![b'a'; size];
                    text[at] = bytes as u8;
                    text[(at + 7) % size] ^= (bytes >> 8) as u8;
                    strings.known(&text);
                    assert!(strings.patience > PATIENCE * 8 / 10, "{at} of {size}");
                }
            }
        }
    }

    /// The strings a message should have by now.
    #[derive(Clone, Default)]
    struct Model {
        texts: Vec<Vec<u8>>,
        /// Whether the tree has to find them.
        tree: bool,
    }

    impl Model {
        fn put(&mut self, strings: &mut Strings, text: &[u8]) {
            if self.tree {
                strings.patience = 0;
            }
            let known = self.texts.iter().position(|one| one == text);
            assert_eq!(
                strings.known(text),
                known,
                "{text:?} behind {:?}",
                self.texts
            );
            if known.is_none() {
                self.texts.push(text.to_vec());
            }
            self.check(strings);
        }

        /// Whether everything in the strings is as it has to be.
        fn check(&self, strings: &Strings) {
            assert_eq!(strings.count, self.texts.len());
            assert_eq!(strings.text, self.texts.concat());
            let size = strings.slots.len();
            let taken = strings.slots.iter().filter(|slot| **slot != 0).count();
            assert!(size == 0 || size.is_power_of_two());
            assert_eq!(taken, strings.hashes.len());
            assert!(taken * 2 <= size);
            let (tree, all) = (&strings.tree, self.texts.len());
            assert_eq!(tree.nodes.len(), tree.len().saturating_sub(1));
            // Only the first strings may be missing where others are looked up.
            for found in [strings.ends.len(), taken.max(tree.len())] {
                assert!(
                    found == all || found < all && all <= FEW,
                    "{found} of {all}"
                );
            }
        }

        /// Puts strings, some of them in tries of their own, and takes them all back.
        fn tried(&self, strings: &mut Strings, texts: &[Vec<u8>], deep: usize) {
            let (mark, mut inside) = (strings.mark(), self.clone());
            let (slots, tree) = (strings.slots.clone(), strings.tree.len());
            let links = strings.tree.links.clone();
            for (at, text) in texts.iter().enumerate() {
                inside.put(strings, text);
                if deep > 0 && at % 3 == 0 {
                    inside.tried(strings, &texts[at + 1..], deep - 1);
                }
            }
            strings.undo(mark);
            self.check(strings);
            // Nothing is left of the try, also not where strings were passed on the way to a slot.
            if self.texts.len() > FEW && strings.slots.len() == slots.len() {
                assert_eq!(strings.slots, slots);
            }
            if tree == self.texts.len() {
                assert_eq!(strings.tree.links, links);
            }
        }
    }

    fn numbered(numbers: std::ops::Range<usize>) -> Vec<Vec<u8>> {
        numbers
            .map(|number| format!("string {number}").into_bytes())
            .collect()
    }

    #[test]
    fn strings_are_found_after_any_undo() {
        for tree in [false, true] {
            for count in 0..=130 {
                // All strings behind and before undos that take back none, some or many.
                for more in [0, 1, 2, 7, 8, 9, count, 2 * count + 1] {
                    let mut strings = Strings::new();
                    let mut model = Model {
                        tree,
                        ..Model::default()
                    };
                    model.tried(&mut strings, &numbered(0..more), 0);
                    numbered(0..count)
                        .iter()
                        .for_each(|text| model.put(&mut strings, text));
                    for _ in 0..3 {
                        model.tried(&mut strings, &numbered(count / 2..count + more), 0);
                    }
                    numbered(0..count + more)
                        .iter()
                        .for_each(|text| model.put(&mut strings, text));
                }
            }
            for count in 0..=40 {
                let mut strings = Strings::new();
                let mut model = Model {
                    tree,
                    ..Model::default()
                };
                for number in 0..count {
                    // An undo after every string, with undos inside.
                    model.put(&mut strings, format!("string {number}").as_bytes());
                    model.tried(&mut strings, &numbered(number..number + 9), 2);
                }
                // Back to nothing.
                strings.undo([0; 2]);
                let mut model = Model {
                    tree,
                    ..Model::default()
                };
                numbered(0..count)
                    .iter()
                    .rev()
                    .for_each(|text| model.put(&mut strings, text));
            }
        }
    }

    #[test]
    fn strings_that_share_a_slot_are_found_after_any_undo() {
        // All of them lie in one row of slots, so each undo leaves from the end of that row.
        let bytes =
            |texts: Vec<String>| -> Vec<_> { texts.into_iter().map(String::into_bytes).collect() };
        for texts in [bytes(sharing(60)), bytes(crowding(80))] {
            for count in 0..=40 {
                for tree in [false, true] {
                    let mut strings = Strings::new();
                    let mut model = Model {
                        tree,
                        ..Model::default()
                    };
                    for text in &texts[..count] {
                        model.put(&mut strings, text);
                        model.tried(&mut strings, &texts[count..count + 9], 1);
                    }
                    texts
                        .iter()
                        .rev()
                        .for_each(|text| model.put(&mut strings, text));
                }
            }
        }
    }

    #[test]
    fn the_tree_may_take_over_in_a_try_that_is_taken_back() {
        let texts: Vec<_> = sharing(200).into_iter().map(String::into_bytes).collect();
        // How often that was with fewer strings than a table is made for, and with more.
        let mut taken = [0; 2];
        for count in 0..=60 {
            for patience in [1, 50, 300, 900] {
                let (mut strings, mut model) = (Strings::new(), Model::default());
                texts[..count]
                    .iter()
                    .for_each(|text| model.put(&mut strings, text));
                strings.patience = strings.patience.min(patience);
                if strings.tree.len() > 0 {
                    continue;
                }
                let (mark, mut inside) = (strings.mark(), model.clone());
                texts[count..]
                    .iter()
                    .for_each(|text| inside.put(&mut strings, text));
                assert_eq!(strings.tree.len(), texts.len(), "{count} {patience}");
                taken[usize::from(count >= FEW)] += 1;
                strings.undo(mark);
                assert_eq!(strings.tree.len(), count);
                model.check(&strings);
                texts
                    .iter()
                    .rev()
                    .for_each(|text| model.put(&mut strings, text));
            }
        }
        assert!(taken[0] > 20 && taken[1] > 60, "{taken:?}");
    }

    #[test]
    fn any_strings_are_found_after_any_undo() {
        // Few different bytes, so that many strings begin alike, end inside each other and differ
        // in the highest and lowest bits.
        const BYTES: [u8; 5] = [0, 1, 0x7f, 0x80, 0xff];
        let mut random = Random(7);
        for round in 0..600 {
            let (mut strings, tree) = (Strings::new(), round % 2 == 0);
            let mut models = vec![(
                strings.mark(),
                Model {
                    tree,
                    ..Model::default()
                },
            )];
            let longest = 1 + round % 7;
            for _ in 0..120 {
                match random.below(12) {
                    0 => models.push((strings.mark(), models[models.len() - 1].1.clone())),
                    1 if models.len() > 1 => {
                        // The one below is as it was at the mark.
                        let (mark, _) = models.pop().unwrap();
                        strings.undo(mark);
                        models[models.len() - 1].1.check(&strings);
                    }
                    _ => {
                        let size = random.below(longest + 1);
                        let text: Vec<u8> = (0..size).map(|_| BYTES[random.below(5)]).collect();
                        let last = models.len() - 1;
                        models[last].1.put(&mut strings, &text);
                    }
                }
            }
        }
    }

    #[cfg(feature = "derive")]
    #[test]
    fn tries_take_time_for_what_they_write_and_not_for_what_is_there() {
        use crate::typed::{from_value, Typed};
        use crate::Value;

        #[derive(Typed, Debug, PartialEq)]
        #[hyperfly(crate = "crate")]
        struct List {
            items: Vec<Item>,
        }
        #[derive(Typed, Debug, PartialEq)]
        #[hyperfly(crate = "crate")]
        struct Item {
            name: String,
            id: Id,
        }
        #[derive(Typed, Debug, PartialEq)]
        #[hyperfly(crate = "crate")]
        #[serde(untagged)]
        enum Id {
            Both { name: String, number: u8 },
            Many(Vec<String>),
        }
        let ordinary = (0..20_000).map(|number| format!("item {number}")).collect();
        for (kind, names) in [("ordinary", ordinary), ("equal hashes", sharing(20_000))] {
            let text = |text: &str| Value::Str(text.into());
            let ids = |at: usize| [names[names.len() - 1 - at].clone(), format!("id {at}")];
            let item = |(at, name): (usize, &String)| {
                let id = ids(at).iter().map(|id| text(id)).collect();
                Value::Object(vec![
                    ("name".into(), text(name)),
                    ("id".into(), Value::Array(id)),
                ])
            };
            let items = names.iter().enumerate().map(item).collect();
            let value = Value::Object(vec![("items".into(), Value::Array(items))]);
            let mut list = None;
            let steps = steps(|| list = Some(from_value::<List>(&value).unwrap()));
            // Each name, its two ids, and the first of those once more in the try, back and forth.
            let all: Vec<String> = (0..names.len())
                .flat_map(|at| {
                    let [first, second] = ids(at);
                    [
                        names[at].clone(),
                        first.clone(),
                        first.clone(),
                        first,
                        second,
                    ]
                })
                .collect();
            assert!(
                steps <= bound(&all),
                "{kind}: {steps} steps, {} may be",
                bound(&all)
            );
            let expected = names.iter().enumerate().map(|(at, name)| Item {
                name: name.clone(),
                id: Id::Many(ids(at).into()),
            });
            assert!(
                list.unwrap().items == expected.collect::<Vec<_>>(),
                "{kind}"
            );
        }
    }
}
