//! Offline SMF example. Output files must be new.
#[path = "midi_roll/demo.rs"]
mod demo;
#[path = "midi_roll/pedal.rs"]
mod pedal;
use daw_lab_core::midi::{Edit, Grid, Lane, PianoRoll, RollNote, Velocity};
use std::fs::File;
use std::io::{Read, Write};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn save(path: &str, data: &[u8]) -> Result<()> {
    let mut output = File::create_new(path)?;
    output.write_all(data)?;
    output.sync_all()?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let usage = "midi_roll commands
    demo OUT | pedal-demo OUT | show IN | dump IN | copy IN OUT
    quantize IN OUT TRACK STEP SWING STRENGTH
    set IN OUT INDEX TRACK START LENGTH CHANNEL KEY VELOCITY RELEASE
    tempo IN OUT TICK US_PER_QUARTER
    pedal IN OUT TRACK CHANNEL START END VALUE
    velocity IN OUT TRACK CHANNEL START END FROM TO
    perform IN OUT TRACK CHANNEL START END FROM TO VALUE";
    if let ["pedal-demo", output] = args[..] {
        return save(output, &pedal::pedal_demo());
    }
    if let ["demo", output] = args[..] {
        return save(output, &demo::demo());
    }
    let [cmd, input, ref rest @ ..] = args[..] else {
        return Err(usage.into());
    };
    let mut bytes = Vec::new();
    File::open(input)?
        .take(PianoRoll::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let mut roll = PianoRoll::read(&bytes)?;
    let (output, edits) = match (cmd, rest) {
        ("show", []) => {
            println!(
                "SMF {} | PPQN {} | tracks {}",
                roll.format(),
                roll.ppqn(),
                roll.track_count()
            );
            let map = roll.tempo_map();
            for p in map.points() {
                println!(
                    "tempo {} us/qn at tick {} (frame {} @ 48 kHz)",
                    p.micros_per_quarter,
                    p.tick,
                    map.frame_at(p.tick, 48000)?
                );
            }
            println!("index track start length channel key velocity release");
            for (i, n) in roll.notes().values().enumerate() {
                println!(
                    "{i} {} {} {} {} {} {} {}",
                    n.track, n.start, n.length, n.channel, n.key, n.velocity, n.release
                );
            }
            return Ok(());
        }
        ("dump", []) => {
            println!(
                "smf {} {} {}",
                roll.format(),
                roll.ppqn(),
                roll.track_count()
            );
            for p in roll.tempo_map().points() {
                println!("tempo {} {}", p.tick, p.micros_per_quarter);
            }
            roll.visit_events(|track, tick, data| {
                print!("{track} {tick} ");
                for b in data {
                    print!("{b:02x}");
                }
                println!();
            });
            return Ok(());
        }
        ("pedal" | "velocity" | "perform", [out, track, channel, start, end, params @ ..]) => {
            let lane = Lane {
                track: track.parse()?,
                channel: channel.parse()?,
            };
            let ticks = start.parse()?..end.parse()?;
            if ticks.is_empty() {
                return Err("empty tick interval".into());
            }
            let mut edits = Vec::new();
            if cmd != "pedal" {
                let [from, to, ..] = params else {
                    return Err(usage.into());
                };
                // Velocity is an attack event. Leave keys already down at
                // the left boundary unchanged, even if the pedal holds them.
                let mut ids = roll.select(lane.track, ticks.clone(), 0..=127, Some(lane.channel));
                ids.retain(|id| ticks.contains(&roll.notes()[id].start));
                if ids.is_empty() {
                    return Err("no notes on selected channel in range".into());
                }
                edits.push(Edit::Velocity {
                    ids,
                    attack: Some(Velocity::Ramp {
                        from: from.parse()?,
                        to: to.parse()?,
                    }),
                    release: None,
                });
            }
            match (cmd, params) {
                ("pedal", [value]) | ("perform", [_, _, value]) => edits.push(Edit::Sustain {
                    lane,
                    ticks,
                    value: value.parse()?,
                }),
                ("velocity", [_, _]) => {}
                _ => return Err(usage.into()),
            }
            (*out, edits)
        }
        ("copy", [out]) => (*out, vec![]),
        ("quantize", [out, track, step, swing, strength]) => {
            let track = track.parse::<usize>()?;
            let ids = roll.select(track, 0..u64::MAX, 0..=127, None);
            if ids.is_empty() {
                return Err("no notes on selected track".into());
            }
            let grid = Grid {
                step: step.parse()?,
                swing: swing.parse()?,
                strength: strength.parse()?,
                threshold: 0,
            };
            (
                *out,
                vec![Edit::Quantize {
                    ids,
                    start: Some(grid),
                    end: None,
                }],
            )
        }
        (
            "set",
            [
                out,
                index,
                track,
                start,
                length,
                channel,
                key,
                velocity,
                release,
            ],
        ) => {
            let id = *roll
                .notes()
                .keys()
                .nth(index.parse()?)
                .ok_or("note index out of range")?;
            (
                *out,
                vec![Edit::Set(
                    id,
                    RollNote {
                        track: track.parse()?,
                        start: start.parse()?,
                        length: length.parse()?,
                        channel: channel.parse()?,
                        key: key.parse()?,
                        velocity: velocity.parse()?,
                        release: release.parse()?,
                    },
                )],
            )
        }
        ("tempo", [out, tick, us]) => (
            *out,
            vec![Edit::SetTempo {
                tick: tick.parse()?,
                micros_per_quarter: us.parse()?,
            }],
        ),
        _ => return Err(usage.into()),
    };
    roll.apply(&edits)?;
    let rendered = roll.smf()?;
    if cmd == "perform"
        && rendered != bytes
        && (!roll.undo() || roll.smf()? != bytes || !roll.redo() || roll.smf()? != rendered)
    {
        return Err("group undo/redo mismatch".into());
    }
    PianoRoll::read(&rendered)?;
    save(output, &rendered)
}
