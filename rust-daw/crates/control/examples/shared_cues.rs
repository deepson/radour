// SPDX-License-Identifier: GPL-3.0-or-later
//! cargo run --offline --locked -j1 -p daw-control --example shared_cues
use daw_control::cue_map::{Change, Cue, CueMap, Document, Error, Exchange, Field};
use daw_control::engine::{Session, Snapshot, Transport, Version};
use daw_control::local_collab::{Link, LocalCollab, Pair, Update};
use daw_control::project_transport::{Delivery, Peer};
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::process::{self, Command};
use std::time::Duration;

const ALICE: Peer = Peer(11);
const BOB: Peer = Peer(22);
const ROLE: &str = "DAWLAB_EDIT_EPOCH";

fn base() -> Document {
    Document {
        project: 42,
        id: 8,
        rate: 48000,
        end: 48000,
        cues: vec![Cue {
            id: 5,
            actor: "Анна".into(),
            text: "Слушай.".into(),
            start: 0,
            end: 24000,
        }],
    }
}

fn snapshot(me: Peer) -> Snapshot {
    Snapshot {
        version: Version {
            instance: me.0.to_string(),
            revision: 0,
        },
        session: Session {
            cue_version: 0,
            review_version: 0,
            uuid: "demo".into(),
            name: "Диалог".into(),
            rate: 48000,
            block_size: 256,
            start: 0,
            end: 48000,
            tracks: vec![],
            dirty: false,
            undo: false,
            redo: false,
            follow_regions: true,
            transport: Transport {
                tick: 0,
                analysis: None,
                adjusting: false,
                sample: 1200,
                rolling: false,
                stopped: true,
                auto_play: false,
                master_peak_db: None,
                xruns: 0,
                capture_xruns: 0,
                capture_plugins: None,
                record_enabled: false,
                recording: false,
            },
        },
    }
}

fn run(link: Link, me: Peer, epoch: u128, dir: &Path) -> Result<(), Error> {
    let alice = me == ALICE;
    let other = if alice { BOB } else { ALICE };
    let pair = Pair {
        project: 42,
        epoch,
        me,
        other,
    };
    let mut pipe = Exchange::join(link, pair)?;
    let checkpoint = dir.join(format!("{}.json", me.0));
    if epoch == 2 {
        let mut map = CueMap::restore(&fs::read(checkpoint)?, me)?;
        assert_eq!(pipe.sync(&mut map)?, 1);
        assert_eq!(pipe.sync(&mut map)?, 0);
        let cue = map.cue(5)?;
        assert_eq!(cue.text, "Тише, я слышу шаги.");
        assert_eq!((cue.start, cue.end), (4800, 12000));
        assert_eq!(cue.actor, "Мария");
        fs::File::create_new(dir.join(format!("{}-final.json", me.0)))?.write_all(&map.save()?)?;
        return Ok(());
    }

    let mut map = CueMap::new(base(), me, other)?;
    let mine = if alice { 100 } else { 35000 };
    map.move_cursor(mine)?;
    let text = if alice {
        "Тише."
    } else {
        "Слышишь?"
    };
    let token = map.edit(5, Change::Text(text.into()))?;
    map.edit(
        5,
        if alice {
            Change::Range {
                start: 2400,
                end: 14400,
            }
        } else {
            Change::Actor("Мария".into())
        },
    )?;
    assert_eq!(pipe.sync(&mut map)?, 2);
    assert_eq!(map.cursor(), mine);
    assert_eq!(pipe.other_cursor(), Some(if alice { 35000 } else { 100 }));
    assert_eq!(map.variants(5, Field::Text).len(), 2);
    assert_eq!(map.cue(5)?.text, "Слышишь?");
    if alice {
        assert!(matches!(map.undo(token), Err(Error::Stale)));
        println!(
            "Конфликт текста. Курсоры {} и {}. Оба варианта сохранены.",
            mine,
            pipe.other_cursor().unwrap()
        );
    } else {
        map.undo(token)?;
    }
    pipe.sync(&mut map)?;
    assert_eq!(map.cue(5)?.text, "Тише.");
    assert_eq!(map.variants(5, Field::Text).len(), 1);

    // Hand the same two pipes to the existing playback protocol at a round boundary.
    let state = snapshot(me);
    let mut live = LocalCollab::join(
        pipe.into_link()?,
        pair,
        &state,
        None,
        Duration::from_secs(1),
        0,
    )
    .unwrap();
    if alice {
        live.publish(&state).unwrap();
        assert!(matches!(
            live.receive(),
            Err(daw_control::local_collab::Error::Io(_))
        ));
    } else {
        assert!(matches!(
            live.receive(),
            Ok(Update::Position {
                delivery: Delivery::Ignored,
                ..
            })
        ));
        live.disconnect();
    }
    assert_eq!(map.cursor(), mine);
    map.edit(
        5,
        if alice {
            Change::Range {
                start: 4800,
                end: 12000,
            }
        } else {
            Change::Text("Тише, я слышу шаги.".into())
        },
    )?;
    if alice {
        let pcm: Vec<_> = (0..48000).map(|i| (i as f32 * 0.1).sin() * 0.25).collect();
        let mut preview = map.preview(5, 48000, &pcm)?;
        let mut block = [0.0; 256];
        let mut pos = 4800;
        loop {
            let n = preview.render(&mut block);
            assert_eq!(block[..n], pcm[pos..pos + n]);
            pos += n;
            if n == 0 {
                break;
            }
        }
        assert_eq!(pos, 12000);
        println!(
            "После разрыва локально воспроизведено {} кадров в буфер.",
            pos - 4800
        );
    }
    fs::File::create_new(checkpoint)?.write_all(&map.save()?)?;
    Ok(())
}

fn main() -> Result<(), Error> {
    if let Ok(value) = std::env::var(ROLE) {
        let link = Link {
            inbound: io::stdin().as_fd().try_clone_to_owned()?.into(),
            outbound: io::stdout().as_fd().try_clone_to_owned()?.into(),
        };
        return run(
            link,
            BOB,
            value.parse().map_err(|_| Error::Protocol)?,
            Path::new("."),
        );
    }
    let dir = tempfile::tempdir()?;
    for epoch in [1, 2] {
        let (local, remote) = Link::pair()?;
        let mut guest = Command::new(std::env::current_exe()?)
            .env_clear()
            .env(ROLE, epoch.to_string())
            .current_dir(dir.path())
            .stdin(remote.inbound)
            .stdout(remote.outbound)
            .spawn()?;
        println!("Эпоха {epoch}. PID {} и {}.", process::id(), guest.id());
        let result = run(local, ALICE, epoch, dir.path());
        let status = guest.wait()?;
        result?;
        if !status.success() {
            return Err(Error::Closed);
        }
    }
    let bytes = fs::read(dir.path().join("11-final.json"))?;
    assert_eq!(bytes, fs::read(dir.path().join("22-final.json"))?);
    let map = CueMap::restore(&bytes, ALICE)?;
    let cue = map.cue(5)?;
    println!(
        "Журналы совпали. {} операций. {} [{}..{}) «{}»",
        map.history().len(),
        cue.actor,
        cue.start,
        cue.end,
        cue.text
    );
    Ok(())
}
