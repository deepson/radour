// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use serde_json::json;
use std::io::Write;

const LEFT: &str = "interchange/Test/audiofiles/left.wav";
const RIGHT: &str = "interchange/Test/audiofiles/right.wav";
const MIDI: &str = "interchange/Test/midifiles/keys.mid";
const FULL: &[u8] =
    b"MThd\0\0\0\x06\0\0\0\x01\x4b\0MTrk\0\0\0\x0c\0\x92\x3c\x63\x7f\x82\x3c\0\0\xff\x2f\0";

struct Session {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    file: PathBuf,
    log: PathBuf,
}
impl Session {
    fn new() -> DawResult<Self> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?.join("Test");
        fs::create_dir_all(root.join(LEFT).parent().unwrap())?;
        fs::create_dir_all(root.join(MIDI).parent().unwrap())?;
        let file = root.join("Test.ardour");
        fs::write(&file, b"snapshot")?;
        Ok(Self {
            _tmp: tmp,
            file,
            log: root.join(JOURNAL),
            root,
        })
    }

    fn wave(&self, name: &str, frames: usize) -> DawResult<()> {
        let mut writer = hound::WavWriter::create(
            self.root.join(name),
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for i in 0..frames {
            writer.write_sample((i as f32 - 40.) / 256.)?;
        }
        writer.finalize()?;
        Ok(())
    }

    fn reject(&self, info: &Value) -> DawResult<()> {
        let contents = info.to_string();
        fs::write(&self.log, &contents)?;
        let outcome = salvage(&self.file);
        assert!(outcome.is_err(), "unexpected archive: {outcome:?}");
        assert_eq!(fs::read_to_string(&self.log)?, contents);
        assert_eq!(fs::read(&self.file)?, b"snapshot");
        assert_eq!(self.archives()?, 0);
        Ok(())
    }

    fn archives(&self) -> DawResult<usize> {
        Ok(self
            .root
            .read_dir()?
            .filter_map(Result::ok)
            .filter(|f| f.file_name().to_string_lossy().starts_with("recovered-"))
            .count())
    }
}

fn lane(track: &str, path: &str) -> Value {
    json!({"track":track,"path":path,"paths":[path],"start":337,"rate":48000,"residual":0,"midi":path==MIDI})
}

#[test]
fn different_audio_lengths_cannot_retire_a_group_log() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    s.wave(RIGHT, 40)?;
    let group = json!({"captures":[lane("1",LEFT),lane("2",RIGHT)]});
    s.reject(&group)?;
    let left = fs::read(s.root.join(LEFT))?;
    s.wave(RIGHT, 41)?;
    let archive = salvage(&s.file)?.unwrap();
    assert_eq!(fs::read(s.root.join(LEFT))?, left);
    assert_eq!(
        fs::read_to_string(archive.join("capture.json"))?,
        group.to_string()
    );
    assert_eq!(s.archives()?, 1);
    assert_eq!(salvage(&s.file)?, None);
    assert_eq!(s.archives()?, 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn aliases_of_a_single_inode_are_not_two_captured_channels() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    fs::hard_link(s.root.join(LEFT), s.root.join(RIGHT))?;
    let mut info = lane("1", LEFT);
    info["paths"] = json!([LEFT, RIGHT]);
    s.reject(&info)
}

#[test]
fn undeclared_trailing_pcm_is_not_automatic_success() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    let path = s.root.join(LEFT);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)?
        .write_all(&0.5f32.to_le_bytes())?;
    let original = fs::read(&path)?;
    s.reject(&lane("1", LEFT))?;
    assert_eq!(fs::read(&path)?, original);
    Ok(())
}

#[test]
fn invalid_session_range_does_not_wrap_the_bwf_end() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    let mut info = lane("1", LEFT);
    info["start"] = json!(i64::MAX - 40);
    s.reject(&info)
}

#[test]
fn midi_invalid_clock_and_partial_track_never_retire_the_original() -> DawResult<()> {
    let s = Session::new()?;
    let src = s.root.join(MIDI);
    let mut info = lane("7", MIDI);
    for end in 0..FULL.len() {
        fs::write(&src, &FULL[..end])?;
        s.reject(&info)?;
    }
    fs::write(&src, FULL)?;
    info["rate"] = json!(1);
    s.reject(&info)?;
    info["rate"] = json!(48000);
    info["start"] = json!(u64::MAX);
    s.reject(&info)?;
    Ok(())
}

#[test]
fn a_midi_note_left_open_by_interruption_requires_manual_review() -> DawResult<()> {
    let s = Session::new()?;
    let mut partial = FULL.to_vec();
    partial.drain(26..30);
    partial[21] = 8;
    fs::write(s.root.join(MIDI), &partial)?;
    s.reject(&lane("7", MIDI))
}

#[test]
fn stale_mixed_single_and_group_payload_is_ambiguous() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    s.wave(RIGHT, 41)?;
    let mut info = lane("1", "interchange/Test/audiofiles/not-here.wav");
    info["captures"] = json!([lane("1", LEFT), lane("2", RIGHT)]);
    s.reject(&info)
}

#[test]
fn failure_before_archiving_any_lane_keeps_the_log_and_every_input_retryable() -> DawResult<()> {
    use std::io::{Seek, SeekFrom};
    let s = Session::new()?;
    let info = json!({"captures":[lane("1",LEFT),lane("2",RIGHT),lane("3",MIDI)]});
    s.wave(LEFT, 41)?;
    s.wave(RIGHT, 41)?;
    fs::write(s.root.join(MIDI), FULL)?;
    let left = fs::read(s.root.join(LEFT))?;
    let right = fs::read(s.root.join(RIGHT))?;
    let body = info.to_string();
    fs::write(&s.log, &body)?;
    for fault in 0..6 {
        let outcome = salvage_with(&s.file, |folder| {
            let audio = folder.join("02/Take-337.wav");
            let midi = folder.join("03/capture.mid");
            assert!(audio.exists() && midi.exists());
            match fault {
                0 => return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into()),
                1 => {
                    // Structural checks alone would accept this valid Float32.
                    let mut target = fs::File::options().write(true).open(audio)?;
                    target.seek(SeekFrom::End(-4))?;
                    target.write_all(&(-0.25f32).to_le_bytes())?;
                }
                2 => fs::File::options()
                    .write(true)
                    .open(audio)?
                    .set_len(668 + 40 * 4)?,
                3 => {
                    let mut bytes = FULL.to_vec();
                    bytes[25] -= 1;
                    fs::write(midi, bytes)?;
                }
                4 => fs::create_dir(folder.join("capture.json"))?, // actual rename refusal
                _ => {
                    // The original path is replaced with byte-identical input.
                    let replacement = s.root.join("replacement.wav");
                    fs::write(&replacement, &right)?;
                    fs::rename(replacement, s.root.join(RIGHT))?;
                }
            }
            Ok(())
        });
        assert!(outcome.is_err(), "fault {fault}: {outcome:?}");
        assert_eq!(s.archives()?, 0);
        assert_eq!(fs::read_to_string(&s.log)?, body);
        assert_eq!(fs::read(s.root.join(LEFT))?, left);
        assert_eq!(fs::read(s.root.join(RIGHT))?, right);
        assert_eq!(fs::read(s.root.join(MIDI))?, FULL);
    }
    let archive = salvage(&s.file)?.unwrap();
    assert_eq!(s.archives()?, 1);
    assert_eq!(fs::read_to_string(archive.join("capture.json"))?, body);
    assert_eq!(fs::read(archive.join("03/capture.mid"))?, FULL);
    assert_eq!(salvage(&s.file)?, None);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_newer_or_identically_rewritten_log_must_never_move_with_an_older_take() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    s.wave(RIGHT, 41)?;
    let old = lane("1", LEFT).to_string();
    let new = lane("2", RIGHT).to_string();
    for change in 0..3 {
        fs::write(&s.log, &old)?;
        let expected = if change == 0 { &old } else { &new };
        let outcome = salvage_with(&s.file, |_| {
            // A second cooperative recovery cannot take the same journal.
            assert!(salvage(&s.file).is_err());
            if change == 2 {
                fs::write(&s.log, expected)?;
            } else {
                let next = s.root.join("next.json");
                fs::write(&next, expected)?;
                fs::rename(next, &s.log)?;
            }
            Ok(())
        });
        assert!(outcome.is_err());
        assert_eq!(&fs::read_to_string(&s.log)?, expected);
        assert_eq!(s.archives()?, 0);
    }
    let out = salvage(&s.file)?.unwrap();
    assert_eq!(fs::read_to_string(out.with_file_name("capture.json"))?, new);
    Ok(())
}

#[test]
fn word_padded_chunks_in_a_24_bit_wav_are_not_an_undeclared_tail() -> DawResult<()> {
    let s = Session::new()?;
    // One three-byte JUNK chunk and three three-byte mono frames.
    // The chunk sizes exclude each pad byte, the RIFF size includes both.
    let mut wav = b"RIFF\0\0\0\0WAVEJUNK\x03\0\0\0odd\0fmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(48000u32.to_le_bytes());
    wav.extend(144000u32.to_le_bytes());
    wav.extend(b"\x03\0\x18\0data\x09\0\0\0");
    wav.extend([0, 0, 0x10, 0, 0, 0xe0, 0, 0, 0x40, 0]);
    let size = (wav.len() as u32 - 8).to_le_bytes();
    wav[4..8].copy_from_slice(&size);
    fs::write(s.root.join(LEFT), &wav)?;
    fs::write(&s.log, lane("1", LEFT).to_string())?;
    let out = salvage(&s.file)?.unwrap();
    let samples = hound::WavReader::open(out)?
        .into_samples::<f32>()
        .collect::<hound::Result<Vec<_>>>()?;
    assert_eq!(samples, [0.125, -0.25, 0.5]);
    assert_eq!(fs::read(s.root.join(LEFT))?, wav);
    Ok(())
}

#[test]
fn manual_copy_reports_incomplete_audio_and_midi_without_retiring_the_log() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    let audio = s.root.join(LEFT);
    fs::OpenOptions::new()
        .append(true)
        .open(&audio)?
        .write_all(&0.5f32.to_le_bytes())?;
    let original = fs::read(&audio)?;
    let mut partial = FULL.to_vec();
    partial.drain(26..30);
    partial[21] = 8;
    fs::write(s.root.join(MIDI), &partial)?;
    let log = json!({"captures":[lane("1",LEFT),lane("2",MIDI)]}).to_string();
    fs::write(&s.log, &log)?;
    let dest = tempfile::tempdir()?;
    for _ in 0..2 {
        let (out, saved, total) = extract(&s.log, dest.path())?;
        assert_eq!((saved, total), (2, 2));
        let report: Value = serde_json::from_slice(&fs::read(out.join("report.json"))?)?;
        let rows = &report["channels"];
        for i in 0..2 {
            assert!(rows[i]["warning"].is_string());
            assert!(rows[i]["error"].is_null());
        }
        assert_eq!(rows[0]["frames"], 41);
        assert_eq!(
            fs::read(out.join(rows[1]["output"].as_str().unwrap()))?,
            partial
        );
        assert_eq!(fs::read_to_string(&s.log)?, log);
        assert_eq!(fs::read(&audio)?, original);
    }
    Ok(())
}

#[test]
fn partial_midi_length_vlq_or_event_does_not_consume_a_repairable_log() -> DawResult<()> {
    let s = Session::new()?;
    let info = lane("7", MIDI);
    let path = s.root.join(MIDI);
    for payload in [
        &[0x81, 0x81, 0x81, 0x81, 0][..],
        &[0x81],
        &[0, 0x92, 60],
        &[0, 0xff, 0x2f],
        &[0, 0xff, 0x2f, 0, 0],
        &[0, 0x92, 60, 45, 0x81, 0, 0x82, 60, 0],
    ] {
        let mut bytes = FULL[..18].to_vec();
        bytes.extend((payload.len() as u32).to_be_bytes());
        bytes.extend(payload);
        fs::write(&path, &bytes)?;
        s.reject(&info)?;
        assert_eq!(fs::read(&path)?, bytes);
    }
    // A real zero-velocity note-on closes the matching note.
    let mut off = FULL.to_vec();
    off[27] = 0x92;
    fs::write(&path, &off)?;
    let output = salvage(&s.file)?.unwrap();
    assert_eq!(fs::read(output)?, off);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn post_rename_sync_failure_restores_a_log_without_overwriting_a_new_recording() -> DawResult<()> {
    for concurrent in [false, true] {
        let s = Session::new()?;
        let body = lane("1", LEFT).to_string();
        let other = lane("2", RIGHT).to_string();
        fs::write(&s.log, &body)?;
        let (log, _) = Journal::open(&s.log, Mode::Automatic)?;
        let folder = tempfile::Builder::new()
            .prefix("recovered-")
            .tempdir_in(&s.root)?;
        let archive = folder.path().join("capture.json");
        let result = log.archive_checked(folder, |saved| {
            assert_eq!(fs::read_to_string(saved)?, body);
            assert!(!s.log.exists());
            if concurrent {
                fs::write(&s.log, &other)?;
            }
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into())
        });
        assert!(result.is_err());
        drop(log);
        if concurrent {
            assert_eq!(fs::read_to_string(&s.log)?, other);
            assert_eq!(fs::read_to_string(archive)?, body);
        } else {
            assert_eq!(fs::read_to_string(&s.log)?, body);
            assert_eq!(s.archives()?, 0);
            s.wave(LEFT, 41)?;
            assert!(salvage(&s.file)?.is_some());
        }
    }
    Ok(())
}

#[test]
fn duplicate_path_fields_cannot_hide_a_different_unrecovered_source() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    s.wave(RIGHT, 41)?;
    let first = lane("1", LEFT).to_string();
    let second = lane("2", RIGHT).to_string();
    let mixed = format!(
        r#"{{"path":"interchange/Test/audiofiles/missing.wav",{}"#,
        &first[1..]
    );
    for body in [
        mixed.clone(),
        format!(r#"{{"captures":[{mixed},{second}]}}"#),
    ] {
        fs::write(&s.log, &body)?;
        assert!(
            salvage(&s.file).is_err(),
            "an earlier input was silently discarded"
        );
        assert_eq!(fs::read_to_string(&s.log)?, body);
        assert_eq!(s.archives()?, 0);
    }
    Ok(())
}

#[test]
fn midi_channel_modes_close_only_the_intended_keys() -> DawResult<()> {
    for command in [
        [0xb2, 123, 0],
        [0xb2, 120, 0],
        [0xb1, 123, 0],
        [0x81, 60, 0],
    ] {
        let s = Session::new()?;
        let mut bytes = FULL.to_vec();
        bytes[27..30].copy_from_slice(&command);
        let info = lane("7", MIDI);
        fs::write(s.root.join(MIDI), &bytes)?;
        if command[0] & 15 == 2 {
            fs::write(&s.log, info.to_string())?;
            let saved = salvage(&s.file)?.unwrap();
            assert_eq!(fs::read(saved)?, bytes);
        } else {
            s.reject(&info)?;
        }
    }
    Ok(())
}

#[test]
fn a_group_with_conflicting_positions_or_equal_lengths_after_different_trims_is_retained()
-> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    s.wave(RIGHT, 41)?;
    let left = lane("1", LEFT);
    let mut right = lane("2", RIGHT);
    right["start"] = json!(338);
    s.reject(&json!({"captures":[left,right]}))?;
    s.wave(RIGHT, 42)?;
    right["start"] = left["start"].clone();
    right["residual"] = json!(1);
    s.reject(&json!({"captures":[left,right]}))?;
    Ok(())
}

#[test]
fn short_or_empty_second_channel_does_not_consume_a_stereo_journal() -> DawResult<()> {
    let s = Session::new()?;
    s.wave(LEFT, 41)?;
    let mut pair = lane("1", LEFT);
    pair["paths"] = json!([LEFT, RIGHT]);
    pair["residual"] = json!(1);
    let unchanged = fs::read(s.root.join(LEFT))?;
    for frames in [0, 40, 42] {
        s.wave(RIGHT, frames)?;
        s.reject(&pair)?;
        assert_eq!(fs::read(s.root.join(LEFT))?, unchanged);
    }
    // A one-byte-short final word must not be interpreted as a complete
    // file merely because the decoder can return an earlier prefix.
    s.wave(RIGHT, 41)?;
    let right = s.root.join(RIGHT);
    let f = fs::File::options().write(true).open(&right)?;
    f.set_len(f.metadata()?.len() - 1)?;
    drop(f);
    s.reject(&pair)?;
    s.wave(RIGHT, 41)?;
    let output = salvage(&s.file)?.unwrap();
    let wav = hound::WavReader::open(output)?;
    assert_eq!((wav.duration(), wav.spec().channels), (40, 2));
    assert_eq!(salvage(&s.file)?, None);
    Ok(())
}
