//! The C++ memory functions that meshopt needs for compressing. WebAssembly has no C++ library to bring them.

use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};

/// Room in front of each block for its size, which C++ does not give back. Keeps the block aligned for any type.
const FRONT: usize = 16;

fn layout(bytes: usize) -> Layout {
    let whole = bytes
        .checked_add(FRONT)
        .and_then(|n| Layout::from_size_align(n, FRONT).ok());
    whole.expect("meshopt asks for an impossible amount of memory")
}

/// `operator new`
#[unsafe(no_mangle)]
extern "C" fn _Znwm(bytes: usize) -> *mut u8 {
    let layout = layout(bytes);
    // SAFETY: the layout is never empty, and has room for the size in front of the block.
    unsafe {
        let start = alloc(layout);
        if start.is_null() {
            handle_alloc_error(layout);
        }
        start.cast::<usize>().write(bytes);
        start.add(FRONT)
    }
}

/// `operator delete`
///
/// # Safety
/// The block must come from `_Znwm`, or be null.
#[unsafe(no_mangle)]
unsafe extern "C" fn _ZdlPv(block: *mut u8) {
    if block.is_null() {
        return;
    }
    // SAFETY: `_Znwm` made the block, so its size is in front of it.
    unsafe {
        let start = block.sub(FRONT);
        dealloc(start, layout(start.cast::<usize>().read()));
    }
}
