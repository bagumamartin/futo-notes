//! The flat call boundary between JavaScript and the rule module.
//!
//! WHY THIS EXISTS. wasm-bindgen's default marshaling is the wrong shape for a
//! per-keystroke rule. A `&str` argument mallocs and copies per call; a
//! `Vec<T>` or `serde` return builds a JavaScript object graph one
//! `__wbindgen_*` call at a time; a `String` return arrives as a two-element
//! JavaScript array. Measured on a 10 KB note, `scanTags` spent 27.4 µs inside
//! that machinery and 0.3 µs actually moving the document.
//!
//! So arguments and results move through four reusable buffers instead:
//!
//! | buffer  | direction | holds                                            |
//! |---------|-----------|--------------------------------------------------|
//! | INPUT   | JS → wasm | the UTF-8 bytes of the argument string(s)        |
//! | ARGS    | JS → wasm | how INPUT splits into strings (UTF-16 lengths)   |
//! | OUT_I32 | wasm → JS | integer results: offsets, counts, issue kinds    |
//! | OUT_U8  | wasm → JS | UTF-8 results, when a string genuinely must move |
//!
//! [`header_ptr`] is a fixed address, so JavaScript reads every buffer's
//! pointer and length straight out of linear memory. A hot op is therefore ONE
//! wasm call, taking i32s and returning an i32 — no malloc, no free, no
//! JsValue, no multi-value array. `packages/editor/src/wasm/flat.ts` is the
//! only writer of INPUT/ARGS and the only reader of the outputs; the slot
//! indices below are mirrored there.
//!
//! SINGLE THREADED BY CONSTRUCTION. `wasm32-unknown-unknown` without the
//! `atomics` target feature has exactly one thread, and nothing in this crate
//! calls back into JavaScript, so JavaScript cannot re-enter a rule while one
//! is running. Every accessor hands out a borrow that lives only for the body
//! of one op. That is what makes the `static mut`s below sound.

use core::ptr::addr_of_mut;

/// Header slot indices, mirrored by `packages/editor/src/wasm/flat.ts`.
pub const H_IN_PTR: usize = 0;
pub const H_IN_CAP: usize = 1;
pub const H_ARGS_PTR: usize = 2;
pub const H_ARGS_CAP: usize = 3;
pub const H_I32_PTR: usize = 4;
pub const H_I32_LEN: usize = 5;
pub const H_U8_PTR: usize = 6;
pub const H_U8_LEN: usize = 7;
const HEADER_SLOTS: usize = 8;

static mut HEADER: [u32; HEADER_SLOTS] = [0; HEADER_SLOTS];
static mut INPUT: Vec<u8> = Vec::new();
static mut ARGS: Vec<i32> = Vec::new();
static mut OUT_I32: Vec<i32> = Vec::new();
static mut OUT_U8: Vec<u8> = Vec::new();

fn header() -> &'static mut [u32; HEADER_SLOTS] {
    // SAFETY: see the module header — one thread, no re-entrancy.
    unsafe { &mut *addr_of_mut!(HEADER) }
}

fn input_buffer() -> &'static mut Vec<u8> {
    // SAFETY: as above.
    unsafe { &mut *addr_of_mut!(INPUT) }
}

fn args_buffer() -> &'static mut Vec<i32> {
    // SAFETY: as above.
    unsafe { &mut *addr_of_mut!(ARGS) }
}

fn out_i32() -> &'static mut Vec<i32> {
    // SAFETY: as above.
    unsafe { &mut *addr_of_mut!(OUT_I32) }
}

fn out_u8() -> &'static mut Vec<u8> {
    // SAFETY: as above.
    unsafe { &mut *addr_of_mut!(OUT_U8) }
}

/// Address of the header. Fixed for the life of the module, so JavaScript
/// reads it once at init.
pub fn header_ptr() -> u32 {
    header().as_ptr() as u32
}

/// Make room for `bytes` of UTF-8 input and `strings` entries in the split
/// table, then republish both pointers. JavaScript calls this only when its
/// cached capacity is too small; the buffers never shrink.
pub fn reserve(bytes: u32, strings: u32) {
    let input = input_buffer();
    if input.capacity() < bytes as usize {
        input.reserve(bytes as usize);
    }
    let args = args_buffer();
    if args.capacity() < strings as usize {
        args.reserve(strings as usize);
    }
    let header = header();
    header[H_IN_PTR] = input.as_ptr() as u32;
    header[H_IN_CAP] = input.capacity() as u32;
    header[H_ARGS_PTR] = args.as_ptr() as u32;
    header[H_ARGS_CAP] = args.capacity() as u32;
}

/// The `len` bytes JavaScript wrote into INPUT, as a string.
///
/// # Safety contract
/// `flat.ts` is the only writer, and it produces UTF-8 either with
/// `TextEncoder.encodeInto` or with a loop that stores only bytes it has
/// already proved are < 0x80. This is the same contract wasm-bindgen's own
/// `&str` marshaling relies on (`str::from_utf8_unchecked` over glue-written
/// bytes); re-validating here would add a second pass over every keystroke.
pub fn input(len: u32) -> &'static str {
    let bytes = input_buffer().as_ptr();
    // SAFETY: `flat.ts` wrote `len` bytes of valid UTF-8 there (see above),
    // and `reserve` guaranteed the allocation is at least that big.
    unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(bytes, len as usize)) }
}

/// The `len` bytes of INPUT split into `count` strings, using the UTF-16
/// lengths JavaScript wrote into ARGS.
///
/// UTF-16 lengths rather than a separator character: a note id may legally
/// contain any character, so no byte value is safe to delimit on, while
/// `String.prototype.length` is a size JavaScript already knows.
pub fn input_list(len: u32, count: u32) -> Vec<&'static str> {
    // Read through the pointer, not the `Vec`: `reserve` only grows the
    // ALLOCATION, so the buffer JavaScript writes into is always `len == 0` as
    // far as Rust is concerned. Same reason `input` uses `from_raw_parts`.
    let lengths = unsafe { core::slice::from_raw_parts(args_buffer().as_ptr(), count as usize) };
    let mut rest = input(len);
    // Probe for ASCII ONCE over the whole block, not once per string: there,
    // one UTF-16 unit is one byte and the walk below is unnecessary.
    let ascii = rest.is_ascii();
    let mut out = Vec::with_capacity(count as usize);
    for &length in lengths {
        let want = length.max(0) as usize;
        let bytes = if ascii {
            want.min(rest.len())
        } else {
            let mut units = 0usize;
            let mut bytes = 0usize;
            for character in rest.chars() {
                if units >= want {
                    break;
                }
                units += character.len_utf16();
                bytes += character.len_utf8();
            }
            bytes
        };
        let (head, tail) = rest.split_at(bytes);
        out.push(head);
        rest = tail;
    }
    out
}

/// Publish an integer result. `fill` appends to a cleared, pre-reserved
/// buffer; whatever it leaves behind is what JavaScript reads.
pub fn put_i32(capacity: usize, fill: impl FnOnce(&mut Vec<i32>)) {
    let out = out_i32();
    out.clear();
    out.reserve(capacity);
    fill(out);
    let (ptr, len) = (out.as_ptr() as u32, out.len() as u32);
    let header = header();
    header[H_I32_PTR] = ptr;
    header[H_I32_LEN] = len;
}

/// Publish `text` as the UTF-8 result of the current op and return its byte
/// length, which is what the op returns to JavaScript.
pub fn put_text(text: &str) -> i32 {
    put_text_concat(core::iter::once(text))
}

/// Publish several strings concatenated as the UTF-8 result. Pair it with
/// [`put_i32`] carrying the byte lengths when the caller has to split them
/// back apart.
pub fn put_text_concat<'a>(parts: impl Iterator<Item = &'a str>) -> i32 {
    let out = out_u8();
    out.clear();
    for part in parts {
        out.extend_from_slice(part.as_bytes());
    }
    let (ptr, len) = (out.as_ptr() as u32, out.len() as u32);
    let header = header();
    header[H_U8_PTR] = ptr;
    header[H_U8_LEN] = len;
    len as i32
}

/// The general "several strings out" encoding: the bytes concatenated in
/// OUT_U8, their byte lengths in OUT_I32. Used where no delimiter would be
/// safe. Returns the number of parts.
pub fn put_text_parts<S: AsRef<str>>(parts: &[S]) -> i32 {
    put_text_concat(parts.iter().map(AsRef::as_ref));
    put_i32(parts.len(), |lengths| {
        for part in parts {
            lengths.push(part.as_ref().len() as i32);
        }
    });
    parts.len() as i32
}
