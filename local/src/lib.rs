//! Games against the computer, in the browser. The page calls `call` with a
//! JSON request and reads back a JSON answer (see `local.rs`); `alloc` gives
//! it memory to write the request into.

#![allow(dead_code)]

#[path = "../../src/chess.rs"]
mod chess;
#[path = "../../src/coach.rs"]
mod coach;
#[path = "../../src/engine.rs"]
mod engine;
#[path = "../../src/game.rs"]
mod game;
pub mod local;
mod util;

use std::cell::RefCell;

thread_local!(static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });

/// Room for a request of `len` bytes; `call` takes it back.
#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// Handles the request at `ptr` and returns where the answer is; its
/// length is `out_len()`. The answer stays put until the next call.
///
/// # Safety
/// `ptr` must come from `alloc(len)` with `len` bytes written.
#[no_mangle]
pub unsafe extern "C" fn call(ptr: *mut u8, len: usize) -> *const u8 {
    let input = Vec::from_raw_parts(ptr, len, len.max(1));
    let out = local::handle(&input);
    OUT.with(|o| {
        *o.borrow_mut() = out.into_bytes();
        o.borrow().as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn out_len() -> usize {
    OUT.with(|o| o.borrow().len())
}
