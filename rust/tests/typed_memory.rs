#![cfg(feature = "derive")]
//! What reading a hostile message can make a program reserve. The only test of this file, because
//! it counts every allocation of the process.

use hyperfly_core::typed::{Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Limits};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = System.alloc(layout);
        if !pointer.is_null() {
            let current = CURRENT.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(current, Ordering::SeqCst);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout);
        CURRENT.fetch_sub(layout.size(), Ordering::SeqCst);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn zeros() -> [u64; 128] {
    [0; 128]
}

/// One byte on the wire and a kilobyte in memory.
#[derive(Typed)]
#[allow(dead_code)]
struct Wide {
    first: bool,
    #[hyperfly(skip = "zeros")]
    rest: [u64; 128],
}

/// The most memory that reading `body` holds at once beyond what was there before.
fn peak<T: Typed>(body: &[u8], code: ErrorCode) -> usize {
    let codec = TypedCodec::<T>::with_fingerprint([0; 16], Limits::default());
    let before = CURRENT.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let error = codec.decode_body(body).err().unwrap();
    let peak = PEAK.load(Ordering::SeqCst) - before;
    assert_eq!(error.code(), code);
    peak
}

/// A list of itself, as deep as the limits allow.
#[derive(Typed)]
#[allow(dead_code)]
struct Tree(Vec<Tree>);

#[test]
fn a_count_makes_no_room_the_input_cannot_pay_for() {
    // Every announced element would take a kilobyte: 100 MB for a message of 100 KB.
    let announced = [0xa0, 0x8d, 0x06];
    let mut body = announced.to_vec();
    body.extend(vec![9; 100_000]);
    body.extend([0; 4]);
    let size = body.len();
    let reserved = peak::<Vec<Wide>>(&body, ErrorCode::Marker);
    assert!(reserved < size * 40, "{reserved} bytes for {size}");

    // Lists inside lists, each of which announces as many elements as bytes are left. What one
    // level reserves is still held while the next one reserves.
    let mut body = Vec::new();
    for _ in 0..70 {
        body.extend([0xa0, 0x8d, 0x06]);
    }
    body.extend(vec![0; 100_000]);
    body.extend([0; 4]);
    let size = body.len();
    let reserved = peak::<Tree>(&body, ErrorCode::Depth);
    assert!(reserved < size * 40, "{reserved} bytes for {size}");
}
