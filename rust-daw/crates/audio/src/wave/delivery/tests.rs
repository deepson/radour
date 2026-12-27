// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::wave::{
    Encoding,
    writer::{Spec, WaveWriter},
};
use std::fs;

fn input(path: &Path) {
    let spec = Spec {
        rate: 48000,
        channels: 1,
        encoding: Encoding::I16,
        frames: 4096,
        tpdf_seed: None,
        time_reference: None,
    };
    let mut writer = WaveWriter::new(File::create_new(path).unwrap(), spec).unwrap();
    writer.write_interleaved(&[0.125; 4096]).unwrap();
    writer.finish().unwrap();
}

#[test]
fn partial_or_corrupted_batches_and_changed_sources_are_discarded() {
    for failure in [
        "encoder",
        "payload",
        "different samples",
        "replace",
        "edit",
        "collision",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("input.wav");
        input(&source);
        let out = dir.path().join("set");
        let result = run(
            &source,
            &out,
            &[Codec::Flac, Codec::Mp3],
            Quality::Standard,
            |snapshot, stage, codec, quality| {
                assert!(!out.exists());
                if codec == Codec::Mp3 && failure == "encoder" {
                    assert!(stage.package().join("render.flac").is_file());
                    return Err(io::Error::other("simulated failure of second encoder"));
                }
                codec::encode(snapshot, stage, codec, quality)?;
                if codec == Codec::Mp3 {
                    match failure {
                        "payload" => {
                            let path = stage.package().join("render.flac");
                            let size = path.metadata()?.len();
                            File::options().write(true).open(path)?.set_len(size - 1)?;
                        }
                        "different samples" => {
                            // A perfectly decodable FLAC with the wrong source PCM.
                            let mut staged = File::options()
                                .write(true)
                                .open(stage.root().join(stage::RAW))?;
                            staged.write_all(&[0, 0])?;
                        }
                        "replace" => {
                            let other = dir.path().join("replacement.wav");
                            input(&other);
                            fs::rename(other, &source)?;
                        }
                        "edit" => {
                            let mut bytes = fs::read(&source)?;
                            *bytes.last_mut().unwrap() ^= 1;
                            fs::write(&source, bytes)?;
                        }
                        "collision" => {
                            // Even an empty directory must not be replaced.
                            fs::create_dir(&out)?;
                        }
                        _ => unreachable!(),
                    }
                }
                Ok(())
            },
        );
        let error = result.expect_err(failure);
        if failure == "different samples" {
            assert!(error.to_string().contains("PCM mismatch"));
        }
        if failure == "collision" {
            assert_eq!(error.kind(), ErrorKind::AlreadyExists);
            assert!(out.is_dir());
            assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
            fs::remove_dir(&out).unwrap();
        }
        assert!(!out.exists(), "{failure}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "{failure}");
    }
}

#[test]
fn moving_the_parent_never_redirects_publication_or_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("input.wav");
    input(&source);
    let parent = dir.path().join("parent");
    let moved = dir.path().join("moved");
    fs::create_dir(&parent).unwrap();
    let out = parent.join("batch");
    let result = run(
        &source,
        &out,
        &[Codec::Flac],
        Quality::Standard,
        |snapshot, stage, codec, quality| {
            codec::encode(snapshot, stage, codec, quality)?;
            fs::rename(&parent, &moved)?;
            fs::create_dir(&parent)?;
            Ok(())
        },
    );
    let err = result.unwrap_err();
    assert!(err.to_string().contains("folder moved"), "{err}");
    for folder in [&parent, &moved] {
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    }
}
