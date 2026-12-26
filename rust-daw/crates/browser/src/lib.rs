// SPDX-License-Identifier: GPL-3.0-or-later
//! Single-page WebAssembly adapter. JS copies UTF-8 views before the next
//! mutation. No allocator, file handles or network imports are needed in JS.
use daw_collab::{ActorId, Change, Error, Field, Playback, Presence, Project, ProjectId, Replica};
use daw_cues::Cue;
use std::cell::RefCell;

const A: ActorId = ActorId(1);
const B: ActorId = ActorId(2);

fn project() -> Project {
    Project {
        id: ProjectId(1),
        sample_rate: 48_000.try_into().unwrap(),
    }
}

#[derive(Default)]
struct Lab {
    input: Vec<u8>,
    cues: Vec<Cue>,
    rows: Vec<[f64; 6]>,
    matches: Vec<usize>,
    message: String,
}

thread_local! {
    static LAB: RefCell<Lab> = RefCell::new(Lab::default());
    static PEERS: RefCell<(Presence, Presence)> =
        RefCell::new((Presence::new(project(), A), Presence::new(project(), B)));
}

#[unsafe(no_mangle)]
pub extern "C" fn prepare(size: usize) -> *mut u8 {
    if size > daw_cues::MAX_BYTES {
        return std::ptr::null_mut();
    }
    LAB.with_borrow_mut(|lab| {
        lab.input.resize(size, 0);
        lab.input.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn load_cues() -> i32 {
    LAB.with_borrow_mut(|lab| {
        match daw_cues::parse(&lab.input) {
            Ok(report) => {
                lab.message = report.warning();
                lab.cues = report.cues;
                // JS can read this as one Float64Array. Pointer offsets and
                // lengths on wasm32, and subtitle times, fit exactly in f64.
                lab.rows = lab
                    .cues
                    .iter()
                    .map(|c| {
                        [
                            c.start_ms as f64,
                            c.end_ms as f64,
                            c.actor.as_ptr() as usize as f64,
                            c.actor.len() as f64,
                            c.text.as_ptr() as usize as f64,
                            c.text.len() as f64,
                        ]
                    })
                    .collect();
                lab.cues.len() as i32
            }
            Err(error) => {
                lab.message = error;
                -1
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn filter_cues() -> i32 {
    LAB.with_borrow_mut(|lab| {
        let names = lab
            .cues
            .iter()
            .map(|c| c.actor.as_str())
            .collect::<Vec<_>>();
        let result = std::str::from_utf8(&lab.input)
            .map_err(|_| "Ошибка UTF-8".to_string())
            .and_then(|pattern| daw_cues::filter(pattern, &names));
        match result {
            Ok(matches) => {
                lab.message.clear();
                lab.matches = matches;
                lab.matches.len() as i32
            }
            Err(error) => {
                lab.message = error;
                -1
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rows() -> *const [f64; 6] {
    LAB.with_borrow(|lab| lab.rows.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn matches() -> *const usize {
    LAB.with_borrow(|lab| lab.matches.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn message() -> *const u8 {
    LAB.with_borrow(|lab| lab.message.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn message_len() -> usize {
    LAB.with_borrow(|lab| lab.message.len())
}

fn compare(conflict: bool, a_gain: i16, b_gain: i16) -> Result<String, Error> {
    let mut a = Replica::new(project(), A);
    let mut b = Replica::new(project(), B);
    let intro = a.create(Change::Label("Дубль 1".into()))?;
    let clip = intro.target;
    b.apply(intro)?;
    let left = a.edit(
        clip,
        if conflict {
            Change::GainDb(a_gain)
        } else {
            Change::Label("Финал".into())
        },
    )?;
    let right = b.edit(clip, Change::GainDb(b_gain))?;
    a.apply(right.clone())?;
    b.apply(left)?;
    a.apply(right)?;
    let mut result = String::new();
    for field in [Field::Label, Field::Gain] {
        if a.get(clip, field) != b.get(clip, field) {
            return Ok("Копии расходятся".into());
        }
        match a.get(clip, field).map(|op| &op.change) {
            Some(Change::Label(label)) => result.push_str(label),
            Some(Change::GainDb(db)) => result.push_str(&format!("  ·  {db:+} дБ")),
            _ => {}
        }
    }
    Ok(format!("Обе копии   /   {result}"))
}

#[unsafe(no_mangle)]
pub extern "C" fn merge_edits(conflict: bool, a_gain: i16, b_gain: i16) {
    LAB.with_borrow_mut(|lab| {
        lab.message = compare(conflict, a_gain, b_gain).unwrap_or_else(|e| format!("{e:?}"));
    });
}

/// Run the actual local follow policy on every transport update. No audio.
#[unsafe(no_mangle)]
pub extern "C" fn follow_position(leader_ms: f64, local_ms: f64, enabled: bool) -> f64 {
    PEERS.with_borrow_mut(|(a, b)| {
        let frame = (leader_ms * 48.0).round() as u64;
        let playback = Playback {
            frame,
            playing: false,
        };
        let Ok(state) = a.publish(frame, playback, None) else {
            return local_ms;
        };
        let _ = b.receive(state);
        match b.follow(enabled.then_some(A)) {
            Ok(Some(hint)) => hint.frame as f64 / 48.0,
            _ => local_ms,
        }
    })
}
