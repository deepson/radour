// SPDX-License-Identifier: GPL-3.0-or-later
// Count alloc, realloc and dealloc on this callback thread only. Parallel
// tests and the producer are free to allocate. No logging inside the guard.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Count;
#[global_allocator]
static ALLOCATOR: Count = Count;
thread_local! {
    static OPS: Cell<Option<usize>> = const { Cell::new(None) };
}

fn count() {
    OPS.with(|ops| {
        if let Some(n) = ops.get() {
            ops.set(Some(n + 1));
        }
    });
}

// SAFETY: all allocator methods forward the exact pointer, size and
// alignment to System. The counter uses constant TLS and no allocation.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(p, layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(p, layout, size) }
    }
}

pub fn measure(f: impl FnOnce()) -> usize {
    OPS.set(Some(0));
    f();
    OPS.replace(None).unwrap()
}
