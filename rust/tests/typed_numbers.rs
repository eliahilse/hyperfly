//! Lists of numbers, which are read and written as blocks, held against reading and writing them
//! one by one.

use hyperfly_core::typed::{Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Limits};

/// Numbers no message may hold, and ones that are almost like them.
const ODD: [u64; 14] = [
    1 << 63,
    0x7ff0 << 48,
    0xfff0 << 48,
    0x7ff8 << 48,
    0xffff_ffff_ffff_ffff,
    0x7ff0_0000_0000_0001,
    0,
    1,
    1 << 63 | 1,
    0x7fef_ffff_ffff_ffff,
    0xffef_ffff_ffff_ffff,
    0x47ef_ffff_f000_0000,
    0xc7ef_ffff_efff_ffff,
    0x36a0_0000_0000_0000,
];

/// Any 64 bits, from a fixed start.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ mixed >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ mixed >> 31
    }
}

fn codec<T: Typed>() -> TypedCodec<T> {
    TypedCodec::with_fingerprint([0; 16], Limits::default())
}

/// A count below 128, these numbers, and an empty block.
fn body(count: usize, bits: &[u64]) -> Vec<u8> {
    let mut body = vec![count as u8];
    body.extend(bits.iter().flat_map(|bits| bits.to_le_bytes()));
    body.extend([0; 4]);
    body
}

/// What a list of `count` numbers reads as, or the error and where it is.
fn expected<T>(
    count: usize,
    bits: &[u64],
    narrow: fn(f64) -> Option<T>,
) -> Result<Vec<T>, (ErrorCode, usize)> {
    if count > bits.len() * 8 {
        return Err((ErrorCode::Limit, 1));
    }
    (0..count)
        .map(|at| {
            let bits = *bits
                .get(at)
                .ok_or((ErrorCode::Truncated, 1 + bits.len() * 8))?;
            let value = f64::from_bits(bits);
            if !value.is_finite() || bits == 1 << 63 {
                return Err((ErrorCode::Float, 9 + at * 8));
            }
            narrow(value).ok_or((ErrorCode::Range, 9 + at * 8))
        })
        .collect()
}

fn check<T: Typed + PartialEq + std::fmt::Debug>(
    count: usize,
    bits: &[u64],
    narrow: fn(f64) -> Option<T>,
) {
    let body = body(count, bits);
    // The message itself may start at any address.
    for start in 0..8 {
        let mut moved = vec![0xff; start];
        moved.extend(&body);
        let read = codec::<Vec<T>>().decode_body(&moved[start..]);
        match (read, expected(count, bits, narrow)) {
            (Ok(read), Ok(expected)) => assert_eq!(read, expected),
            (Err(error), Err((code, at))) => {
                assert_eq!(error.code(), code, "{count} of {bits:x?}");
                assert_eq!(error.message(), format!("body byte {at}"), "{bits:x?}");
            }
            (read, expected) => panic!("{read:?} and not {expected:?}"),
        }
    }
}

fn check_both(count: usize, bits: &[u64]) {
    check::<f64>(count, bits, Some);
    check::<f32>(count, bits, |value| {
        let value = value as f32;
        value.is_finite().then_some(value)
    });
}

#[test]
fn every_length_reads_what_one_by_one_gives() {
    let mut random = Random(1);
    for count in 0..=100 {
        let fine: Vec<u64> = (0..count).map(|at| (at as f64 * 0.37).to_bits()).collect();
        check_both(count, &fine);
        // Any bits at all: about one number in two thousand is not finite, and most are no `f32`.
        let any: Vec<u64> = (0..count).map(|_| random.next()).collect();
        check_both(count, &any);
        // Too few numbers.
        for left in [count / 2, count.saturating_sub(1)] {
            check_both(count, &fine[..left]);
        }
    }
}

#[test]
fn a_bad_number_is_found_wherever_it_is() {
    for count in (1..=20).chain([31, 32, 33, 63, 64, 65, 100]) {
        for at in 0..count {
            for odd in ODD {
                let mut bits = vec![1.5f64.to_bits(); count];
                bits[at] = odd;
                check_both(count, &bits);
                // The first of two is the one that counts.
                bits[count - 1] = f64::NAN.to_bits();
                check_both(count, &bits);
            }
        }
    }
}

/// Reads the same numbers as arrays of `N`.
fn check_array<const N: usize>(bits: &[u64]) {
    let body = body(0, bits);
    let narrow = |value: f64| (value as f32).is_finite().then_some(value as f32);
    let read = codec::<[f64; N]>().decode_body(&body[1..]);
    let single = codec::<[f32; N]>().decode_body(&body[1..]);
    // A list has its count in front, so its errors are one byte further on.
    let same = |error: &hyperfly_core::Error, (code, at): (ErrorCode, usize)| {
        let at = if code == ErrorCode::Limit { 0 } else { at - 1 };
        assert_eq!(error.code(), code, "{N} of {bits:x?}");
        assert_eq!(error.message(), format!("body byte {at}"), "{bits:x?}");
    };
    match (read, expected(N, bits, Some)) {
        (Ok(read), Ok(expected)) => assert_eq!(read[..], expected),
        (Err(error), Err(expected)) => same(&error, expected),
        (read, expected) => panic!("{read:?} and not {expected:?}"),
    }
    match (single, expected(N, bits, narrow)) {
        (Ok(read), Ok(expected)) => assert_eq!(read[..], expected),
        (Err(error), Err(expected)) => same(&error, expected),
        (read, expected) => panic!("{read:?} and not {expected:?}"),
    }
}

fn check_arrays<const N: usize>() {
    let mut random = Random(3);
    for left in 0..=N {
        check_array::<N>(&vec![1.5f64.to_bits(); left]);
        check_array::<N>(&(0..left).map(|_| random.next()).collect::<Vec<_>>());
    }
    for at in 0..N {
        for odd in ODD {
            let mut bits = vec![1.5f64.to_bits(); N];
            bits[at] = odd;
            check_array::<N>(&bits);
        }
    }
}

#[test]
fn arrays_read_what_one_by_one_gives() {
    check_arrays::<1>();
    check_arrays::<2>();
    check_arrays::<3>();
    check_arrays::<4>();
    check_arrays::<7>();
    check_arrays::<16>();
    check_arrays::<33>();
}

#[test]
fn numbers_are_written_as_one_by_one() {
    let mut random = Random(2);
    let written = |values: &[f64]| {
        let mut body = vec![values.len() as u8];
        for value in values {
            // A message has no negative zero.
            let value = if *value == 0.0 { 0.0 } else { *value };
            body.extend(value.to_le_bytes());
        }
        body.extend([0; 4]);
        body
    };
    for count in 0..=100 {
        let mut values: Vec<f64> = (0..count)
            .map(|_| f64::from_bits(random.next()))
            .map(|value| if value.is_finite() { value } else { -0.0 })
            .collect();
        assert_eq!(
            codec().encode_body(&values).unwrap(),
            written(&values),
            "{values:?}"
        );
        let singles: Vec<f32> = values.iter().map(|value| (value % 1e30) as f32).collect();
        let wide: Vec<f64> = singles.iter().map(|value| f64::from(*value)).collect();
        assert_eq!(codec().encode_body(&singles).unwrap(), written(&wide));
        for at in 0..count {
            for odd in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                let fine = std::mem::replace(&mut values[at], odd);
                let error = codec().encode_body(&values).unwrap_err();
                assert_eq!(error.code(), ErrorCode::Float);
                values[at] = fine;
            }
        }
    }
}

#[test]
fn lists_of_numbers_count_as_a_level() {
    let mut limits = Limits::default();
    limits.max_depth = 1;
    let codec = TypedCodec::<Vec<Vec<f64>>>::with_fingerprint([0; 16], limits);
    let code = |body: &[u8]| {
        let error = codec.decode_body(body).unwrap_err();
        (error.code(), error.message().to_owned())
    };
    assert!(codec.encode_body(&vec![vec![]]).is_ok());
    let error = codec.encode_body(&vec![vec![1.0]]).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Depth);
    let body = [&[1, 1][..], &1f64.to_le_bytes(), &[0; 4]].concat();
    assert_eq!(code(&body), (ErrorCode::Depth, "body byte 2".to_owned()));
}

#[cfg(feature = "derive")]
#[test]
fn an_array_holds_nothing_from_behind_a_bad_number() {
    use std::cell::Cell;
    thread_local! {
        static LAST: Cell<[f64; 3]> = const { Cell::new([9.0; 3]) };
    }
    /// Says what it held, which a program can see after an error too.
    #[derive(Typed)]
    #[serde(transparent)]
    struct Seen {
        numbers: [f64; 3],
    }
    impl Drop for Seen {
        fn drop(&mut self) {
            LAST.set(self.numbers);
        }
    }
    let numbers = [1.0, f64::NAN, 3.0].map(f64::to_bits);
    let error = codec::<Seen>().decode_body(&body(0, &numbers)[1..]).err();
    assert_eq!(error.unwrap().message(), "body byte 16");
    assert_eq!(LAST.get(), [1.0, 0.0, 0.0]);
}
