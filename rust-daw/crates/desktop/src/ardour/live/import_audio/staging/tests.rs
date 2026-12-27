// SPDX-License-Identifier: GPL-3.0-or-later
use super::super::{
    channels::{Channels, Preview, prepare},
    stage, stage_inputs, with_stage,
};
use super::fs;

fn fixture(path: &std::path::Path) {
    let mut wav = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 3,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for i in 0..192i16 {
        wav.write_sample(i).unwrap();
    }
    wav.finalize().unwrap();
}

#[test]
fn validate_the_entire_set_before_copying_even_the_first_file() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let out = tempfile::tempdir().unwrap();
    let first = dir.join("first.wav");
    let empty = dir.join("empty.wav");
    let long = dir.join(format!("{}a.wav", "Я".repeat(62)));
    let missing = dir.join("missing.wav");
    fixture(&first);
    fs::write(&empty, []).unwrap();
    fixture(&long);
    for last in [empty, long, missing] {
        assert!(stage(out.path(), &[first.clone(), last]).is_err());
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    }
    let conflict = dir.join("3-first.wav");
    fixture(&conflict);
    assert!(stage(out.path(), &[first.clone(), conflict, first.clone()]).is_err());
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    #[cfg(target_os = "linux")]
    {
        let huge = dir.join("sparse.wav");
        fs::File::create_new(&huge)
            .unwrap()
            .set_len(super::LIMIT)
            .unwrap();
        assert!(stage(out.path(), &[first, huge]).is_err());
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn accept_a_long_directory_and_exactly_128_byte_utf8_leaf_without_truncation() {
    let root = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut dir = root.path().to_owned();
    for _ in 0..12 {
        dir.push("д".repeat(49));
        fs::create_dir(&dir).unwrap();
    }
    let leaf = format!("{}.wav", "Я".repeat(62));
    assert_eq!(leaf.len(), 128);
    let path = dir.join(&leaf);
    fixture(&path);
    let paths = [path.clone()];
    let preview = Preview::inspect(&paths, 48000, 0, 480000).unwrap();
    let names = stage_inputs(out.path(), &paths, Some(&preview)).unwrap();
    assert_eq!(names.as_slice(), std::slice::from_ref(&leaf));
    assert_eq!(
        fs::read(out.path().join(&leaf)).unwrap(),
        fs::read(path).unwrap()
    );
    // Adding the channel suffix would silently exceed the engine's limit.
    assert!(prepare(out.path(), &names, 48000, None, Channels::Split).is_err());
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn reject_replacement_with_the_same_length_and_modification_time() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let out = tempfile::tempdir().unwrap();
    let path = dir.join("voice.wav");
    let replacement = dir.join("other.wav");
    fixture(&path);
    let paths = [path.clone()];
    let (_, entries) = super::plan(&paths).unwrap();
    let preview = Preview::inspect(&paths, 48000, 0, 480000).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut data = fs::read(&path).unwrap();
    *data.last_mut().unwrap() ^= 32;
    fs::write(&replacement, data).unwrap();
    fs::File::open(&replacement)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    assert!(entries[0].copy(out.path(), None).is_err());
    assert!(entries[0].check().is_err());
    assert!(stage_inputs(out.path(), &paths, Some(&preview)).is_err());
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);

    let (_, entries) = super::plan(&paths).unwrap();
    fs::rename(&path, &replacement).unwrap();
    std::os::unix::fs::symlink(&replacement, &path).unwrap();
    assert!(super::open(&path).is_err());
    assert!(entries[0].copy(out.path(), None).is_err());
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
}

#[test]
fn abort_before_engine_submission_cleans_already_split_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("take.wav");
    fixture(&path);
    let original = fs::read(&path).unwrap();
    let result = with_stage(root.path(), |dir| {
        let names = stage(dir, std::slice::from_ref(&path))?;
        let (outputs, _) = prepare(dir, &names, 48000, None, Channels::Split)?;
        assert_eq!(outputs.len(), 3);
        assert!(outputs.iter().all(|p| dir.join(p).is_file()));
        Err("cancelled before submission".into())
    });
    assert_eq!(
        result.unwrap_err().to_string(),
        "cancelled before submission"
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    assert_eq!(fs::read(path).unwrap(), original);
}
