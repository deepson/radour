// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Stamp, positions, read, verify};
use crate::ardour::live::import_audio::{Channels, Quality, channels, with_stage};
use daw_lab_audio::wave::{
    Encoding,
    writer::{Spec, WaveWriter},
};
use std::{fs, path::Path};

fn metadata(raw: u64, rate: u32, frames: u64, width: u16) -> Stamp {
    Stamp::new("recording.wav", Ok(Some(raw)), rate, width, frames).unwrap()
}

fn fixture(dir: &Path, name: &str, channels: u16, rate: u32, at: u64) {
    let spec = Spec {
        channels,
        rate,
        frames: 31,
        encoding: Encoding::I16,
        time_reference: Some(at),
        tpdf_seed: None,
    };
    let mut writer = WaveWriter::new(fs::File::create_new(dir.join(name)).unwrap(), spec).unwrap();
    writer
        .write_interleaved(&vec![0.125; 31 * usize::from(channels)])
        .unwrap();
    writer.finish().unwrap();
}

#[test]
fn split_and_src_preserve_positions_that_cannot_be_rebuilt_from_output_tags() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // In 48 kHz frames the origins are 1, 0.5 and 1. Rounding them
    // individually would collapse the entire group to a single position.
    fixture(dir, "later.wav", 3, 48000, 1);
    fixture(dir, "first.wav", 2, 96000, 1);
    fixture(dir, "same.wav", 1, 96000, 2);
    let inputs = ["later.wav".into(), "first.wav".into(), "same.wav".into()];
    let sources = read(dir, &inputs).unwrap();
    assert_eq!(
        positions(&sources, 48000, 0, 48000, None, Channels::Split, None).unwrap(),
        [1; 6]
    );
    let anchored = |mode| {
        positions(
            &sources,
            48000,
            0,
            48000,
            Some(36000),
            mode,
            Some(Quality::High),
        )
        .unwrap()
    };
    assert_eq!(anchored(Channels::Mono(1)), [36001, 36000, 36001]);
    assert_eq!(
        anchored(Channels::Split),
        [36001, 36001, 36001, 36000, 36000, 36001]
    );
    let quality = Some(Quality::High);
    let (outputs, count) =
        channels::prepare(dir, &inputs, 48000, quality, Channels::Split).unwrap();
    assert_eq!(count, 2);
    verify(&sources, dir, &outputs, 48000, quality, Channels::Split).unwrap();
    assert!(read(dir, &outputs).unwrap().iter().all(|s| s.raw == 1));
    assert!(
        verify(
            &sources,
            dir,
            &outputs[..5],
            48000,
            quality,
            Channels::Split
        )
        .is_err()
    );
    let mut swapped = outputs.clone();
    swapped.swap(0, 3);
    assert!(verify(&sources, dir, &swapped, 48000, quality, Channels::Split).is_err());
}

#[test]
fn late_failure_drops_the_entire_prepared_group() {
    let tmp = tempfile::tempdir().unwrap();
    let result = with_stage(tmp.path(), |dir| {
        fixture(dir, "one.wav", 2, 44100, 44100);
        fixture(dir, "two.wav", 3, 48000, 48000);
        let inputs = ["one.wav".into(), "two.wav".into()];
        let originals = read(dir, &inputs)?;
        let (outputs, _) = channels::prepare(dir, &inputs, 48000, None, Channels::Split)?;
        verify(&originals, dir, &outputs, 48000, None, Channels::Split)?;
        let last = outputs.last().unwrap();
        fs::remove_file(dir.join(last))?;
        fixture(dir, last, 1, 48000, 48001);
        verify(&originals, dir, &outputs, 48000, None, Channels::Split)?;
        Ok("unexpected success".into())
    });
    assert!(result.unwrap_err().to_string().contains("two-ch03.wav"));
    assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
}

#[test]
fn boundary_is_per_clip_and_end_is_exclusive() {
    let four_hours = 4 * 3600 * 48000;
    let limit = 1i64 << 48;
    let check = |at, frames| {
        positions(
            &[metadata(at, 48000, frames, 1)],
            48000,
            0,
            limit,
            None,
            Channels::Native,
            None,
        )
    };
    assert!(check(0, four_hours).is_ok());
    assert!(check(0, four_hours + 1).is_err());
    assert!(check((limit - 1) as u64, 1).is_ok());
    assert!(check((limit - 1) as u64, 2).is_err());
    assert!(check(limit as u64, 1).is_err());
    let short = metadata(0, 384000, 1, 1);
    assert!(positions(&[short], 8000, 0, 10, Some(1), Channels::Native, None).is_err());
    let late = metadata(86400 * 48000, 48000, 9, 1);
    let batch = [late, metadata(0, 48000, 1, 16)];
    let place = |at, mode| positions(&batch, 48000, 4, 10, Some(at), mode, None);
    assert_eq!(
        place(10, Channels::Mono(1)).unwrap(),
        [86400 * 48000i64 + 10, 10]
    );
    assert!(place(3, Channels::Mono(1)).is_err());
    assert!(place(11, Channels::Mono(1)).is_err());
    assert!(place(i64::MAX, Channels::Mono(1)).is_err());
    assert!(place(10, Channels::Split).is_err());
}

fn for_drop(paths: Vec<std::path::PathBuf>) -> crate::ardour::live::import_audio::Batch {
    use crate::ardour::live::import_audio::Batch;
    let preview = channels::Preview::inspect(&paths, 48000, 0, 48000).unwrap();
    Batch {
        files: paths,
        track: "new".into(),
        at: 9200,
        midi: None,
        midi_views: vec![],
        quality: Some(Quality::High),
        stamped: true,
        relative: true,
        stream: None,
        channels: Channels::Split,
        preview: Some(std::sync::Arc::new(preview)),
    }
}

#[test]
fn one_stamped_edit_in_file_order_even_when_first_is_not_earliest() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(dir, "later.wav", 3, 48000, 1);
    fixture(dir, "first.wav", 2, 96000, 1);
    let batch = for_drop(vec![dir.join("later.wav"), dir.join("first.wav")]);
    let scratch = tempfile::tempdir().unwrap();
    let command = |batch: crate::ardour::live::import_audio::Batch| {
        let stage = tempfile::tempdir_in(scratch.path()).unwrap();
        batch.prepare(stage.path(), 48000, 0, 48000).map(|p| p.0)
    };
    let clip = command(batch.clone()).unwrap();
    assert_eq!(clip["op"], "clip.import_stamped");
    assert_eq!(clip["track"], "new");
    assert_eq!(clip["at"], 9201);
    assert_eq!(
        clip["positions"],
        serde_json::json!([9201, 9201, 9201, 9200, 9200])
    );
    assert_eq!(clip["files"].as_array().unwrap().len(), 5);
    let mut mono = batch.clone();
    mono.channels = Channels::Mono(2);
    mono.track = "77".into();
    let clip = command(mono.clone()).unwrap();
    assert_eq!(clip["track"], "77");
    assert_eq!(clip["positions"], serde_json::json!([9201, 9200]));
    mono.relative = false;
    assert_eq!(
        command(mono).unwrap()["positions"],
        serde_json::json!([1, 1])
    );
    for mode in [Channels::Native, Channels::Mono(3)] {
        let mut incompatible = batch.clone();
        incompatible.channels = mode;
        assert!(command(incompatible).is_err());
    }
    let mut missing = batch.clone();
    missing.preview = None;
    assert!(command(missing).is_err());
    let mut changed_order = batch.clone();
    changed_order.files.reverse();
    assert!(command(changed_order).is_err());
    // An identical header on a different inode is still a new source.
    let replacement = dir.join("replacement.wav");
    fs::copy(&batch.files[1], &replacement).unwrap();
    fs::rename(replacement, &batch.files[1]).unwrap();
    assert!(command(batch).is_err());
    assert_eq!(scratch.path().read_dir().unwrap().count(), 0);
}

#[test]
fn explicit_src_knows_the_exact_exclusive_end_while_native_reserves_the_ceiling() {
    let edge = 1i64 << 48;
    let clip = [metadata(0, 44100, 3, 1)];
    let place = |start, quality| {
        positions(
            &clip,
            48000,
            0,
            edge,
            Some(start),
            Channels::Native,
            quality,
        )
    };
    assert!(place(edge - 3, None).is_err());
    assert_eq!(place(edge - 4, None).unwrap(), [edge - 4]);
    assert_eq!(place(edge - 3, Some(Quality::High)).unwrap(), [edge - 3]);
    assert!(place(edge - 2, Some(Quality::High)).is_err());
}

#[test]
#[cfg(unix)]
fn one_hour_sparse_poly_bwf_preflights_every_output_and_rate_without_copying() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("concert.wav");
    let file = fs::File::create_new(&path).unwrap();
    let spec = Spec {
        channels: 3,
        rate: 48000,
        frames: 48000 * 3600,
        encoding: Encoding::I16,
        time_reference: Some(0),
        tpdf_seed: None,
    };
    drop(WaveWriter::new(&file, spec).unwrap());
    file.set_len(spec.file_bytes().unwrap()).unwrap();
    let preview = channels::Preview::inspect(&[path], 96000, 0, 48000).unwrap();
    let check = |mode, quality| preview.preview_origins(mode, Some(122), quality);
    let error = check(Channels::Split, None).unwrap_err();
    assert!(error.contains("concert.wav") && error.contains("2 ГиБ"));
    assert_eq!(check(Channels::Mono(2), None).unwrap(), [122]);
    assert!(check(Channels::Mono(2), Some(Quality::Standard)).is_err());
    assert_eq!(tmp.path().read_dir().unwrap().count(), 1);
}
