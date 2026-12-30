use hyperfly_core::{
    Codec, CompileOptions, ErrorCode, Field, GrammarCase, GrammarNum, GrammarToken, Limits, Node,
    Plan, Profile, ProfileColumn, Value,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct CountingAllocator;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALLOCATION_TEST: Mutex<()> = Mutex::new(());

fn track_alloc(size: usize) {
    let current = CURRENT.fetch_add(size, Ordering::SeqCst) + size;
    PEAK.fetch_max(current, Ordering::SeqCst);
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        if !ptr.is_null() {
            track_alloc(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc_zeroed(layout);
        if !ptr.is_null() {
            track_alloc(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
        CURRENT.fetch_sub(layout.size(), Ordering::SeqCst);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = System.realloc(ptr, layout, new_size);
        if !new_ptr.is_null() {
            if new_size >= layout.size() {
                track_alloc(new_size - layout.size());
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::SeqCst);
            }
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn write_uleb(out: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn packed_body(expected: usize, blob: &[u8]) -> Vec<u8> {
    let mut body = vec![1, 2]; // One row, packed string column.
    write_uleb(&mut body, expected);
    write_uleb(&mut body, blob.len());
    body.extend_from_slice(blob);
    body
}

fn string_row(s: String) -> Value {
    Value::Array(vec![Value::Object(vec![("s".into(), Value::Str(s))])])
}

#[cfg(feature = "deflate")]
#[test]
fn packed_inflate_bounds_allocation_and_preserves_validation() {
    let _guard = ALLOCATION_TEST.lock().unwrap();
    let ir = Node::Array {
        element: Box::new(Node::Struct(vec![Field {
            name: "s".into(),
            ty: Node::Str,
            optional: false,
            nullable: false,
        }])),
        length: None,
    };
    let default_codec =
        Codec::compile(ir.clone(), CompileOptions::new().with_plan(Plan::Columnar)).unwrap();
    let mut limits = Limits::default();
    limits.max_total_bytes = u64::MAX;
    limits.max_byte_amplification = u64::MAX;
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_limits(limits),
    )
    .unwrap();

    let mut expands_then_fails = miniz_oxide::deflate::compress_to_vec(&vec![0u8; 1 << 20], 6);
    expands_then_fails.pop();
    for blob in [
        &[0xff][..],
        &[0x03, 0x00][..],
        &[0x01][..],
        &expands_then_fails[..],
    ] {
        let body = packed_body((1 << 28) - 1, blob);
        assert_eq!(
            default_codec
                .decode_body(&body)
                .unwrap_err()
                .code()
                .as_str(),
            "limit"
        );
        let baseline = CURRENT.load(Ordering::SeqCst);
        PEAK.store(baseline, Ordering::SeqCst);
        let result = codec.decode_body(&body);
        let peak = PEAK.load(Ordering::SeqCst).saturating_sub(baseline);
        assert_eq!(result.unwrap_err().code().as_str(), "packed");
        assert!(peak < 16 * 1024 * 1024, "decode allocated {peak} bytes");
    }

    let prefix: String = (0..4096)
        .map(|i| char::from(b'a' + (i * 7 % 26) as u8))
        .collect();
    let far_reference = format!("{prefix}{}{prefix}", "-".repeat(70 * 1024));
    let texts = [0, 1, 64 * 1024, 64 * 1024 + 1, 300_000]
        .map(|len| "x".repeat(len))
        .into_iter()
        .chain([far_reference]);
    for text in texts {
        let len = text.len();
        let blob = miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 6);
        let body = packed_body(len, &blob);
        let value = string_row(text);
        assert_eq!(codec.decode_body(&body).unwrap(), value);
        let encoded = codec.encode_body(&value).unwrap();
        if len > 1 {
            assert_eq!(encoded[1], 2, "encoder should select packing");
        }
        assert_eq!(codec.decode_body(&encoded).unwrap(), value);

        let mut trailing_blob = blob.clone();
        trailing_blob.push(0);
        let mut invalid_bodies = vec![
            packed_body(len, &trailing_blob),
            packed_body(len, &blob[..blob.len() - 1]),
            packed_body(len + 1, &blob),
        ];
        if len > 0 {
            invalid_bodies.push(packed_body(len - 1, &blob));
        }
        for invalid in invalid_bodies {
            assert_eq!(
                codec.decode_body(&invalid).unwrap_err().code().as_str(),
                "packed"
            );
        }
    }
}

#[test]
fn grammar_budget_fails_before_rendering() {
    let _guard = ALLOCATION_TEST.lock().unwrap();
    let ir = Node::Array {
        element: Box::new(Node::Struct(vec![Field {
            name: "s".into(),
            ty: Node::Str,
            optional: false,
            nullable: false,
        }])),
        length: None,
    };
    let profile = Profile::new(
        2,
        vec![ProfileColumn::new(0).with_grammar(vec![
            GrammarToken::Lit("x".repeat(1 << 20)),
            GrammarToken::Num(GrammarNum {
                base: 16,
                len: 1,
                case: GrammarCase::Lower,
            }),
        ])],
    );
    let mut limits = Limits::default();
    limits.max_total_bytes = 0;
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_limits(limits)
            .with_pack(false)
            .with_profile(profile),
    )
    .unwrap();
    let baseline = CURRENT.load(Ordering::SeqCst);
    PEAK.store(baseline, Ordering::SeqCst);
    let result = codec.decode_body(&[1, 3, 0, 0, 0]);
    let peak = PEAK.load(Ordering::SeqCst).saturating_sub(baseline);
    assert_eq!(result.unwrap_err().code(), ErrorCode::Limit);
    assert!(peak < 512 * 1024, "decode allocated {peak} bytes");
}

#[cfg(not(feature = "deflate"))]
#[test]
fn packing_requested_without_deflate() {
    let _guard = ALLOCATION_TEST.lock().unwrap();
    let ir = Node::Array {
        element: Box::new(Node::Struct(vec![Field {
            name: "s".into(),
            ty: Node::Str,
            optional: false,
            nullable: false,
        }])),
        length: None,
    };
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_pack(true),
    )
    .unwrap();
    let encoded = codec.encode_body(&string_row("x".repeat(4096))).unwrap();
    assert_eq!(encoded[1], 0);
    for (length, code) in [(1, ErrorCode::Unsupported), (1 << 26, ErrorCode::Limit)] {
        assert_eq!(
            codec
                .decode_body(&packed_body(length, &[]))
                .unwrap_err()
                .code(),
            code
        );
    }
}

#[test]
fn pooled_input_is_checked_before_allocating_for_counts_or_text() {
    let _guard = ALLOCATION_TEST.lock().unwrap();
    let check = |ir, body: &[u8], budget, expected, ceiling| {
        let mut limits = Limits::default();
        limits.max_total_bytes = budget;
        let codec = Codec::compile(
            ir,
            CompileOptions::new()
                .with_limits(limits)
                .with_plan(Plan::Pooled),
        )
        .unwrap();
        let baseline = CURRENT.load(Ordering::SeqCst);
        PEAK.store(baseline, Ordering::SeqCst);
        let result = codec.decode_body(body);
        let peak = PEAK.load(Ordering::SeqCst).saturating_sub(baseline);
        assert_eq!(result.unwrap_err().code(), expected);
        eprintln!("{expected}: {peak} bytes peak over baseline");
        assert!(peak < ceiling, "decode allocated {peak} bytes");
    };
    let array = || Node::Array {
        element: Box::new(Node::Str),
        length: None,
    };
    let map = || Node::Map(Box::new(Node::Bool));
    let mut count = Vec::new();
    write_uleb(&mut count, 1 << 24);
    count.extend_from_slice(&[0; 4]);
    for ir in [array(), map()] {
        check(ir, &count, 0, ErrorCode::Limit, 64 << 10);
    }

    // The text block cannot pay the one-byte floor for map entries.
    let mut body = Vec::new();
    let len = 1 << 20;
    write_uleb(&mut body, len);
    body.resize(body.len() + len, b'x');
    body.extend_from_slice(&(len as u32).to_le_bytes());
    check(map(), &body, 0, ErrorCode::Limit, 64 << 10);
    check(Node::Str, &body, 0, ErrorCode::Limit, 64 << 10);
    body[0] |= 1;
    check(Node::Str, &body, 0, ErrorCode::Range, 64 << 10);

    // One long introduction followed by many repeats. Only the first copy fits.
    let mut repeats = Vec::new();
    write_uleb(&mut repeats, 4096);
    write_uleb(&mut repeats, 2 * len);
    repeats.resize(repeats.len() + 4095, 1);
    repeats.resize(repeats.len() + len, b'x');
    repeats.extend_from_slice(&(len as u32).to_le_bytes());
    check(
        array(),
        &repeats,
        len as u64,
        ErrorCode::Limit,
        len + (256 << 10),
    );

    let mut duplicate = vec![2];
    write_uleb(&mut duplicate, 2 * len);
    duplicate.extend_from_slice(&[1, 1]); // First value then repeated key, no second value.
    duplicate.resize(duplicate.len() + len, b'x');
    duplicate.extend_from_slice(&(len as u32).to_le_bytes());
    check(
        map(),
        &duplicate,
        (2 * len) as u64,
        ErrorCode::Duplicate,
        len + (64 << 10),
    );
}
