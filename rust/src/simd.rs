//! The check of the text of a message, 16 bytes at a time where the processor has vectors for it:
//! SSE2 on x86-64, NEON on 64-bit ARM, and SIMD in WebAssembly when the build turns `simd128` on.
//! Which one is known when the program is built. Everywhere else the standard library does it.
//!
//! This is the only module with unsafe code. What it offers is safe to call with anything.

/// The text in `bytes` and whether all of it is ASCII, or `None` when it is not UTF-8.
pub(crate) fn utf8(bytes: &[u8]) -> Option<(&str, bool)> {
    #[cfg(any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        all(
            target_arch = "aarch64",
            target_feature = "neon",
            target_endian = "little"
        ),
        all(target_arch = "wasm32", target_feature = "simd128"),
    ))]
    if bytes.len() >= vectors::LEAST {
        let ascii = vectors::utf8(bytes)?;
        // SAFETY: the bytes are UTF-8, or the line above would have returned.
        return Some((unsafe { std::str::from_utf8_unchecked(bytes) }, ascii));
    }
    let text = std::str::from_utf8(bytes).ok()?;
    Some((text, text.is_ascii()))
}

/// Whether a byte has its place in UTF-8 can be told from the three before it. So the rules are
/// comparisons, and a vector goes through them for 16 bytes at once, whatever text it is.
#[cfg(any(
    all(target_arch = "x86_64", target_feature = "sse2"),
    all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ),
    all(target_arch = "wasm32", target_feature = "simd128"),
))]
mod vectors {
    use super::family::{all, and, any, bytes, equal, least, or, xor, Bytes};

    /// Shorter texts take less time in the standard library. There have to be [`BLOCK`] bytes.
    pub(super) const LEAST: usize = 128;
    /// How many bytes are looked at in one step: 64, and the three before them.
    const BLOCK: usize = 67;

    /// Whether these at least [`LEAST`] bytes are ASCII, or `None` when they are not UTF-8.
    pub(super) fn utf8(text: &[u8]) -> Option<bool> {
        let (first, last) = (text.first_chunk::<16>()?, text.last_chunk::<BLOCK>()?);
        // Zeros in front of the text, and zeros behind it: those do not go on with a scalar value
        // that the text has begun.
        let (mut front, mut end) = ([0; 19], [0; 19]);
        front[3..].copy_from_slice(first);
        end[..16].copy_from_slice(&last[BLOCK - 16..]);
        let mut wrong = or(misplaced(&front), misplaced(&end));
        let mut seen = or(part(&front, 3), part(&end, 0));
        let mut step = |block: &[u8; BLOCK]| {
            let together = or(
                or(part(block, 0), part(block, 16)),
                or(part(block, 32), or(part(block, 48), part(block, 51))),
            );
            // ASCII is right everywhere, also behind the three bytes before the 64.
            if any(and(together, all(0x80))) {
                seen = or(seen, together);
                for window in block.windows(19).step_by(16) {
                    wrong = or(wrong, misplaced(window));
                }
            }
        };
        let mut rest = &text[first.len() - 3..];
        while let Some(block) = rest.first_chunk() {
            step(block);
            rest = &rest[64..];
        }
        // Fewer than 64 bytes are left, so the last ones are looked at with some before them.
        step(last);
        (!any(wrong)).then(|| !any(and(seen, all(0x80))))
    }

    /// The 16 bytes at `at`, which the compiler loads at once. If there were fewer, it would take
    /// bytes that no text has.
    #[inline(always)]
    fn part(text: &[u8], at: usize) -> Bytes {
        let part = text.get(at..).and_then(|rest| rest.first_chunk());
        bytes(part.map_or(u128::MAX, |part| u128::from_le_bytes(*part)))
    }

    /// Of 16 bytes behind three others, those that UTF-8 does not have at their place: not zero.
    #[inline(always)]
    fn misplaced(window: &[u8]) -> Bytes {
        // Each byte, and the ones before it.
        let (byte, one) = (part(window, 3), part(window, 2));
        let (two, three) = (part(window, 1), part(window, 0));
        // 110xxxxx, 1110xxxx and 11110xxx begin 2, 3 and 4 bytes, and 10xxxxxx are the others.
        let inside = equal(and(byte, all(0xc0)), all(0x80));
        let due = or(least(one, 0xc0), or(least(two, 0xe0), least(three, 0xf0)));
        // These would begin what fits in fewer bytes, or what is above U+10FFFF.
        let never = or(equal(and(byte, all(0xfe)), all(0xc0)), least(byte, 0xf5));
        // So would these together with the byte behind them, or a surrogate: E0 80 to 9F,
        // ED A0 to BF, F0 80 to 8F and F4 90 to BF.
        let (from_90, from_a0) = (least(byte, 0x90), least(byte, 0xa0));
        let three_bytes = or(
            and(equal(one, all(0xe0)), xor(from_a0, all(0xff))),
            and(equal(one, all(0xed)), from_a0),
        );
        let four_bytes = or(
            and(equal(one, all(0xf0)), xor(from_90, all(0xff))),
            and(equal(one, all(0xf4)), from_90),
        );
        or(or(xor(inside, due), never), or(three_bytes, four_bytes))
    }
}

/// 16 bytes and what [`vectors`] does with them. Comparisons give FF for yes and 0 for no. None of
/// it goes through an address.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod family {
    use core::arch::wasm32::*;

    pub(super) type Bytes = v128;

    #[inline(always)]
    pub(super) fn bytes(bits: u128) -> Bytes {
        u64x2(bits as u64, (bits >> 64) as u64)
    }
    #[inline(always)]
    pub(super) fn all(byte: u8) -> Bytes {
        u8x16_splat(byte)
    }
    #[inline(always)]
    pub(super) fn equal(a: Bytes, b: Bytes) -> Bytes {
        u8x16_eq(a, b)
    }
    /// Whether each byte is at least this one.
    #[inline(always)]
    pub(super) fn least(bytes: Bytes, byte: u8) -> Bytes {
        u8x16_ge(bytes, all(byte))
    }
    #[inline(always)]
    pub(super) fn or(a: Bytes, b: Bytes) -> Bytes {
        v128_or(a, b)
    }
    #[inline(always)]
    pub(super) fn and(a: Bytes, b: Bytes) -> Bytes {
        v128_and(a, b)
    }
    #[inline(always)]
    pub(super) fn xor(a: Bytes, b: Bytes) -> Bytes {
        v128_xor(a, b)
    }
    /// Whether any bit is set.
    #[inline(always)]
    pub(super) fn any(bytes: Bytes) -> bool {
        v128_any_true(bytes)
    }
}

/// The same with NEON.
#[cfg(all(
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
))]
mod family {
    use core::arch::aarch64::*;

    pub(super) type Bytes = uint8x16_t;

    #[inline(always)]
    pub(super) fn bytes(bits: u128) -> Bytes {
        // SAFETY: the instructions here need nothing but a processor that has them. This module is
        // there only when the program is built for NEON, which goes for all functions in it.
        unsafe { vreinterpretq_u8_p128(bits) }
    }
    #[inline(always)]
    pub(super) fn all(byte: u8) -> Bytes {
        // SAFETY: as above.
        unsafe { vdupq_n_u8(byte) }
    }
    #[inline(always)]
    pub(super) fn equal(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { vceqq_u8(a, b) }
    }
    /// Whether each byte is at least this one.
    #[inline(always)]
    pub(super) fn least(bytes: Bytes, byte: u8) -> Bytes {
        // SAFETY: as above.
        unsafe { vcgeq_u8(bytes, all(byte)) }
    }
    #[inline(always)]
    pub(super) fn or(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { vorrq_u8(a, b) }
    }
    #[inline(always)]
    pub(super) fn and(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { vandq_u8(a, b) }
    }
    #[inline(always)]
    pub(super) fn xor(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { veorq_u8(a, b) }
    }
    /// Whether any bit is set.
    #[inline(always)]
    pub(super) fn any(bytes: Bytes) -> bool {
        // SAFETY: as above.
        unsafe { vmaxvq_u8(bytes) != 0 }
    }
}

/// The same with SSE2.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
mod family {
    use core::arch::x86_64::*;

    pub(super) type Bytes = __m128i;

    #[inline(always)]
    pub(super) fn bytes(bits: u128) -> Bytes {
        // SAFETY: the instructions here need nothing but a processor that has them. This module is
        // there only when the program is built for SSE2, which goes for all functions in it.
        unsafe { _mm_set_epi64x((bits >> 64) as i64, bits as i64) }
    }
    #[inline(always)]
    pub(super) fn all(byte: u8) -> Bytes {
        // SAFETY: as above.
        unsafe { _mm_set1_epi8(byte as i8) }
    }
    #[inline(always)]
    pub(super) fn equal(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { _mm_cmpeq_epi8(a, b) }
    }
    /// Whether each byte is at least this one. SSE2 compares signed bytes only, but it knows the
    /// larger of two unsigned ones.
    #[inline(always)]
    pub(super) fn least(bytes: Bytes, byte: u8) -> Bytes {
        // SAFETY: as above.
        unsafe { _mm_cmpeq_epi8(_mm_max_epu8(bytes, all(byte)), bytes) }
    }
    #[inline(always)]
    pub(super) fn or(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { _mm_or_si128(a, b) }
    }
    #[inline(always)]
    pub(super) fn and(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { _mm_and_si128(a, b) }
    }
    #[inline(always)]
    pub(super) fn xor(a: Bytes, b: Bytes) -> Bytes {
        // SAFETY: as above.
        unsafe { _mm_xor_si128(a, b) }
    }
    /// Whether any bit is set.
    #[inline(always)]
    pub(super) fn any(bytes: Bytes) -> bool {
        // SAFETY: as above.
        unsafe { _mm_movemask_epi8(_mm_cmpeq_epi8(bytes, _mm_setzero_si128())) != 0xffff }
    }
}

#[cfg(test)]
mod tests {
    use super::utf8;

    /// Holds the answer against the one of the standard library.
    fn check(bytes: &[u8]) {
        let expected = std::str::from_utf8(bytes).ok();
        let expected = expected.map(|text| (text, text.is_ascii()));
        assert_eq!(utf8(bytes), expected, "{bytes:02x?}");
    }

    /// The bytes next to which a rule begins or ends.
    const EDGES: [u8; 25] = [
        0x00, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1, 0xec,
        0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xf8, 0xff,
    ];

    /// Every row of `size` of these bytes.
    fn rows(size: u32) -> impl Iterator<Item = Vec<u8>> {
        let count = EDGES.len();
        (0..count.pow(size)).map(move |row| {
            let digit = |place| row / count.pow(place) % count;
            (0..size).map(|place| EDGES[digit(place)]).collect()
        })
    }

    #[test]
    fn every_row_of_bytes_is_judged_as_by_the_standard_library() {
        for filler in ["a", "é", "漢", "🚀"] {
            // The row stands at the front, at the end, and over the places where vectors meet.
            let mut text: Vec<u8> = filler.bytes().cycle().take(204).collect();
            for at in [0, 12, 60, 72, 84, 132, 144, 192, 200] {
                for row in rows(3) {
                    let old: [u8; 3] = [text[at], text[at + 1], text[at + 2]];
                    text[at..at + 3].copy_from_slice(&row);
                    check(&text);
                    // With the row at the very end.
                    check(&text[..(at + 3).max(128)]);
                    text[at..at + 3].copy_from_slice(&old);
                }
            }
        }
        let mut text = vec![b'a'; 140];
        for row in rows(4) {
            text[77..81].copy_from_slice(&row);
            check(&text);
        }
    }

    #[test]
    fn every_length_and_place_is_judged_as_by_the_standard_library() {
        for filler in ["a", "é", "漢", "🚀", "aé漢🚀"] {
            let text: Vec<u8> = filler.bytes().cycle().take(420).collect();
            for start in 0..33 {
                for size in 0..=330 {
                    check(&text[start..start + size]);
                }
            }
            for size in [128, 129, 143, 144, 191, 207, 208, 300] {
                for at in 0..size {
                    for byte in EDGES {
                        let mut text = text[..size].to_vec();
                        text[at] = byte;
                        check(&text);
                    }
                }
            }
        }
    }

    #[test]
    fn any_mixture_is_judged_as_by_the_standard_library() {
        const PARTS: [&str; 9] = [
            "a",
            "abcdefgh",
            "é",
            "漢",
            "🚀",
            "\u{800}",
            "\u{10ffff}",
            "\u{d7ff}",
            "\u{e000}",
        ];
        let mut seed = 5u64;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        for round in 0..40_000 {
            let kinds = 1 + round % PARTS.len();
            let count = next(200);
            let text = (0..count).flat_map(|_| PARTS[next(kinds)].bytes());
            let mut text: Vec<u8> = text.collect();
            for _ in 0..next(3).min(text.len()) {
                let at = next(text.len());
                text[at] = EDGES[next(EDGES.len())];
            }
            check(&text);
        }
    }

    /// A text that is valid around the `row` bytes at `at`, in characters like this one.
    fn around(filler: char, size: usize, at: usize, row: usize) -> Vec<u8> {
        let fill = |size: usize| {
            let rest = "a".repeat(size % filler.len_utf8());
            rest + &filler.to_string().repeat(size / filler.len_utf8())
        };
        let text = [fill(at), "a".repeat(row), fill(size - at - row)];
        text.concat().into_bytes()
    }

    /// Puts each of these rows of `SIZE` bytes, lowest first, at each of these places.
    fn prove<const SIZE: usize>(rows: impl Iterator<Item = u32>, places: &[usize]) -> u64 {
        let fillers = ['a', 'é', '漢', '🚀'];
        let texts = fillers.iter().flat_map(|filler| {
            let text = |at: &usize| (*at, filler.is_ascii(), around(*filler, TEXT, *at, SIZE));
            places.iter().map(text)
        });
        let mut texts: Vec<_> = texts.collect();
        let mut count = 0;
        for row in rows {
            let mut bytes = [0; SIZE];
            bytes.copy_from_slice(&row.to_le_bytes()[..SIZE]);
            // Whole characters end before the row, and others begin behind it.
            let valid = std::str::from_utf8(&bytes).is_ok();
            for (at, ascii, text) in &mut texts {
                text[*at..*at + SIZE].copy_from_slice(&bytes);
                let expected = valid.then_some(*ascii && bytes.is_ascii());
                let found = utf8(text).map(|(_, ascii)| ascii);
                assert_eq!(found, expected, "{bytes:02x?} at {at}");
            }
            count += texts.len() as u64;
        }
        count
    }

    /// The size of the texts of [`prove`]. Vectors begin at 0, at every 16th byte from 16 to 128,
    /// at 89, 105, 121, 137 and 140, and for the three bytes before each up to three bytes sooner.
    const TEXT: usize = 153;

    /// `cargo test --release --lib -- --ignored` takes a minute for it.
    #[test]
    #[ignore = "goes through four billion texts"]
    fn all_rows_of_bytes_are_judged_as_by_the_standard_library() {
        use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
        const PARTS: u32 = 64;
        let (next, count) = (AtomicU32::new(0), AtomicU64::new(0));
        let work = || loop {
            let part = next.fetch_add(1, Ordering::Relaxed);
            if part >= PARTS {
                break;
            }
            if part == 0 {
                let places: Vec<usize> = (0..TEXT).collect();
                let one = prove::<1>(0..1 << 8, &places);
                count.fetch_add(
                    one + prove::<2>(0..1 << 16, &places[..TEXT - 1]),
                    Ordering::Relaxed,
                );
            }
            // Every row of three, and every row of four that begins with F0 to F7.
            let rows = part * (1 << 24) / PARTS..(part + 1) * (1 << 24) / PARTS;
            let places = [
                0, 1, 11, 12, 13, 14, 15, 16, 29, 30, 31, 45, 47, 62, 63, 77, 78, 79, 80, 87, 88,
                103, 119, 135, 136, 138, 139, 148, 149, 150,
            ];
            let mut texts = prove::<3>(rows.clone(), &places);
            for lead in 0xf0..=0xf7 {
                let rows = rows.clone().map(|row| row << 8 | lead);
                texts += prove::<4>(rows, &[13, 78, 86, 149]);
            }
            count.fetch_add(texts, Ordering::Relaxed);
        };
        // WebAssembly has one thread and cannot start others.
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        std::thread::scope(|scope| {
            (1..threads.min(6)).for_each(|_| drop(scope.spawn(work)));
            work();
        });
        println!("{} texts", count.into_inner());
    }
}
