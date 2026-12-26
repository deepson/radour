// SPDX-License-Identifier: GPL-3.0-or-later
//! C ABI shared with gtk2_ardour/dub_cues.h. Inputs are borrowed only for
//! the call, and a single boxed result owns all returned arrays and strings.

use crate::{Cue, MAX_ACTOR, MAX_BYTES, MAX_CUES, MAX_PATTERN, filter, parse};
use std::ffi::c_int;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::{ptr, slice, str};

#[repr(C)]
struct Bytes {
    data: *const u8,
    size: usize,
}

impl From<&str> for Bytes {
    fn from(value: &str) -> Self {
        Self {
            data: value.as_ptr(),
            size: value.len(),
        }
    }
}

#[repr(C)]
struct Row {
    start_ms: i64,
    end_ms: i64,
    actor: Bytes,
    text: Bytes,
}

#[repr(C)]
pub struct View {
    ok: c_int,
    message: Bytes,
    count: usize,
    cues: *const Row,
    indices: *const usize,
}

// repr(C) guarantees view has offset zero. All pointers reference heap
// buffers which remain fixed after construction, including during boxing.
#[repr(C)]
struct Owner {
    view: View,
    message: String,
    cues: Vec<Cue>,
    rows: Vec<Row>,
    indices: Vec<usize>,
}

enum Output {
    Parsed(crate::Report),
    Filtered(Vec<usize>),
}

fn export(f: impl FnOnce() -> Result<Output, String>) -> *const View {
    catch_unwind(AssertUnwindSafe(|| {
        let result = f();
        let ok = result.is_ok() as c_int;
        let (message, cues, indices) = match result {
            Ok(Output::Parsed(report)) => (report.warning(), report.cues, Vec::new()),
            Ok(Output::Filtered(indices)) => (String::new(), Vec::new(), indices),
            Err(error) => (error, Vec::new(), Vec::new()),
        };
        let rows: Vec<Row> = cues
            .iter()
            .map(|cue| Row {
                start_ms: cue.start_ms,
                end_ms: cue.end_ms,
                actor: cue.actor.as_str().into(),
                text: cue.text.as_str().into(),
            })
            .collect();
        let view = View {
            ok,
            message: message.as_str().into(),
            count: rows.len() + indices.len(),
            cues: if rows.is_empty() {
                ptr::null()
            } else {
                rows.as_ptr()
            },
            indices: if indices.is_empty() {
                ptr::null()
            } else {
                indices.as_ptr()
            },
        };
        Box::into_raw(Box::new(Owner {
            view,
            message,
            cues,
            rows,
            indices,
        }))
        .cast::<View>()
        .cast_const()
    }))
    .unwrap_or(ptr::null())
}

// The caller must provide a valid, immutable array for the call, per header.
unsafe fn borrow<'a, T>(data: *const T, size: usize, limit: usize) -> Result<&'a [T], String> {
    if size > limit {
        return Err("Превышен допустимый размер входных данных".into());
    }
    if size == 0 {
        return Ok(&[]);
    }
    if data.is_null() || !data.is_aligned() {
        return Err("Ошибка входного буфера".into());
    }
    // SAFETY: caller provides size initialized elements; all limits are
    // below isize::MAX / size_of::<T>() on supported targets.
    Ok(unsafe { slice::from_raw_parts(data, size) })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn daw_cues_parse(data: Bytes) -> *const View {
    export(|| {
        if data.size > MAX_BYTES {
            return Err("Размер файла субтитров превышает 32 МиБ".into());
        }
        // SAFETY: the C buffers are borrowed only during this call.
        let input = unsafe { borrow(data.data, data.size, MAX_BYTES) }?;
        parse(input).map(Output::Parsed)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn daw_cues_filter(
    pattern: Bytes,
    actors: *const Bytes,
    count: usize,
) -> *const View {
    export(|| {
        if pattern.size > MAX_PATTERN {
            return Err(format!(
                "Размер регулярного выражения превышает {MAX_PATTERN} байт"
            ));
        }
        // SAFETY: the C buffers are borrowed only during this call.
        let pattern = unsafe { borrow(pattern.data, pattern.size, MAX_PATTERN) }?;
        let pattern = str::from_utf8(pattern).map_err(|_| "Ошибка кодировки фильтра")?;
        let actors = unsafe { borrow(actors, count, MAX_CUES) }?;
        let mut names = Vec::with_capacity(count);
        let mut remaining = MAX_BYTES * 2; // UTF-16 to UTF-8 expansion
        for actor in actors {
            let bytes = unsafe { borrow(actor.data, actor.size, remaining.min(MAX_ACTOR)) }?;
            remaining -= bytes.len();
            names.push(str::from_utf8(bytes).map_err(|_| "Ошибка кодировки имени")?);
        }
        filter(pattern, &names).map(Output::Filtered)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn daw_cues_free(result: *const View) {
    if !result.is_null() {
        // SAFETY: only original result pointers may be passed here once.
        // The released fields have no custom Drop implementations.
        unsafe { drop(Box::from_raw(result.cast_mut().cast::<Owner>())) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_panic_cannot_cross_the_abi() {
        assert!(export(|| panic!("fixture")).is_null());
    }

    #[test]
    fn empty_and_invalid_buffers() {
        // SAFETY: null inputs are explicitly checked before dereferencing.
        unsafe {
            let empty = daw_cues_filter("".into(), ptr::null(), 0);
            assert_eq!((*empty).ok, 1);
            assert_eq!((*empty).count, 0);
            daw_cues_free(empty);
            for result in [
                daw_cues_filter("".into(), ptr::null(), 1),
                daw_cues_filter("".into(), ptr::null(), usize::MAX),
                daw_cues_parse(Bytes {
                    data: ptr::null(),
                    size: MAX_BYTES + 1,
                }),
                daw_cues_parse(Bytes {
                    data: ptr::null(),
                    size: 2,
                }),
            ] {
                assert_eq!((*result).ok, 0);
                assert!((*result).message.size > 0);
                daw_cues_free(result);
            }
            daw_cues_free(ptr::null());
        }
    }
}
