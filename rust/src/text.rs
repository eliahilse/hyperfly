//! Strings are measured in UTF-16 code units on the wire and in bytes in memory. This goes from
//! one to the other, a word at a time.

/// The units of a word of UTF-8, one sum for each of its bytes. A scalar value has one unit, and
/// two above U+FFFF; they are counted at the byte that begins it.
#[inline(always)]
fn word(bytes: &[u8]) -> u64 {
    const LOWEST: u64 = 0x0101_0101_0101_0101;
    let word = u64::from_le_bytes(bytes.try_into().unwrap_or_default());
    // The upper bits of each byte: 10 inside a scalar value, 1111 at the front of four bytes.
    let inside = word >> 7 & !(word >> 6) & LOWEST;
    let wide = word >> 7 & word >> 6 & word >> 5 & word >> 4 & LOWEST;
    LOWEST - inside + wide
}

/// The units that begin in these bytes, which are a few words.
#[inline(always)]
fn words<const N: usize>(bytes: &[u8; N]) -> usize {
    let sums = bytes.chunks_exact(8).map(word).sum::<u64>();
    // At most one unit for each byte, so the sum of all eight fits in the uppermost.
    (sums.wrapping_mul(0x0101_0101_0101_0101) >> 56) as usize
}

/// The units that a byte of UTF-8 begins.
#[inline(always)]
fn byte(byte: u8) -> usize {
    usize::from(byte & 0xc0 != 0x80) + usize::from(byte >= 0xf0)
}

/// How many UTF-16 code units `text` has.
pub(crate) fn utf16_len(text: &str) -> usize {
    let mut rest = text.as_bytes();
    let mut units = 0;
    while let Some((bytes, after)) = rest.split_first_chunk::<32>() {
        units += words(bytes);
        rest = after;
    }
    while let Some((bytes, after)) = rest.split_first_chunk::<8>() {
        units += words(bytes);
        rest = after;
    }
    units + rest.iter().map(|next| byte(*next)).sum::<usize>()
}

/// How many bytes the first `units` UTF-16 code units of `text` take, or `None` when it has fewer
/// or the last of them is half of a scalar value.
pub(crate) fn utf16_end(text: &str, units: usize) -> Option<usize> {
    let (mut left, mut rest) = (units, text.as_bytes());
    while let Some((bytes, after)) = rest.split_first_chunk::<32>() {
        let Some(behind) = left.checked_sub(words(bytes)) else {
            break;
        };
        (left, rest) = (behind, after);
    }
    while let Some((bytes, after)) = rest.split_first_chunk::<8>() {
        let Some(behind) = left.checked_sub(words(bytes)) else {
            break;
        };
        (left, rest) = (behind, after);
    }
    let start = text.len() - rest.len();
    for (at, next) in rest.iter().enumerate() {
        let units = byte(*next);
        if units > 0 && left == 0 {
            return Some(start + at);
        }
        left = left.checked_sub(units)?;
    }
    (left == 0).then_some(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// By the standard library.
    fn end(text: &str, mut units: usize) -> Option<usize> {
        let mut chars = text.chars();
        while units > 0 {
            units = units.checked_sub(chars.next()?.len_utf16())?;
        }
        Some(text.len() - chars.as_str().len())
    }

    #[test]
    fn texts_of_every_width_are_measured_as_by_the_standard_library() {
        const ALL: [&str; 9] = [
            "a", "\u{7f}", "\u{80}", "é", "\u{7ff}", "\u{800}", "漢", "\u{ffff}", "🚀",
        ];
        let mut seed = 1u64;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        for round in 0..400 {
            // Some texts are of one width only.
            let (first, kinds) = [(0, 9), (0, 1), (3, 1), (6, 1), (8, 1)][round % 5];
            let text: String = (0..round / 4).map(|_| ALL[first + next(kinds)]).collect();
            let units = text.encode_utf16().count();
            assert_eq!(utf16_len(&text), units, "{text}");
            for count in (0..=units + 2).chain([usize::MAX]) {
                assert_eq!(
                    utf16_end(&text, count),
                    end(&text, count),
                    "{count} of {text}"
                );
            }
        }
    }
}
