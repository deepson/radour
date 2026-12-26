#![cfg(unix)]

use daw_lab_audio::library::{Format, Library, Notes, Query, Report};
use hound::{SampleFormat, WavSpec, WavWriter};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("selected");
    fs::create_dir(&root).unwrap();
    let index = dir.path().join("library.index");
    (dir, root, index)
}

fn scan(lib: &mut Library, root: &Path) -> Report {
    let job = lib.start_scan(vec![root.to_owned()]).unwrap();
    lib.apply(job).unwrap()
}

fn signal(i: i32) -> i16 {
    ((i * 193) % 60001 - 30000) as i16
}

fn wav(path: &Path, offset: i32) {
    let spec = WavSpec {
        channels: 2,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut out = WavWriter::create(path, spec).unwrap();
    for i in 0..12000 {
        let v = signal(i + offset);
        out.write_sample(v).unwrap();
        out.write_sample(-v).unwrap();
    }
    out.finalize().unwrap();
}

fn float_wav(path: &Path, samples: &[f32]) {
    let spec = WavSpec {
        channels: 1,
        sample_rate: 44100,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    let mut out = WavWriter::create(path, spec).unwrap();
    for &v in samples {
        out.write_sample(v).unwrap();
    }
    out.finalize().unwrap();
}

fn favorite() -> Notes {
    Notes {
        tags: vec![" ШАГ ".into(), "шаг".into(), "Фоли".into()],
        favorite: true,
    }
}

#[test]
fn wav_and_flac_pcm_metadata_and_seek() {
    let (_dir, root, index) = fixture();
    let original = root.join("a.WAV");
    wav(&original, 0);
    let status = Command::new("flac")
        .args([
            "--silent",
            "--no-utf8-convert",
            "--no-padding",
            "--blocksize=4096",
            "--tag=TITLE=Дверь",
            "--tag=ARTIST=Студия",
            "--tag=BPM=92.5",
            "--tag=INITIALKEY=Dm",
            "-o",
        ])
        .arg(root.join("b.FLAC"))
        .arg(&original)
        .status()
        .unwrap();
    assert!(status.success());
    let mut lib = Library::open(&index).unwrap();
    let report = scan(&mut lib, &root);
    assert_eq!(report.indexed, 2, "{report:?}");
    let mut peaks = vec![0f32; 128];
    for i in 0..12000 {
        let bin = i as usize * 128 / 12000;
        peaks[bin] = peaks[bin].max(signal(i).unsigned_abs() as f32 / 32768.);
    }
    for hit in lib.search(Query::default()) {
        let m = hit.metadata;
        assert_eq!(
            (m.channels, m.rate, m.frames, m.bits),
            (2, 48000, 12000, Some(16))
        );
        assert_eq!(m.seconds(), 0.25);
        assert_eq!(m.peaks, peaks);
        if hit.path == original {
            assert_eq!(m.format, Format::Wav);
            assert!(m.bpm.is_none());
        } else {
            assert_eq!(m.format, Format::Flac);
            assert_eq!(
                (&*m.title, &*m.artist, m.bpm, &*m.key),
                ("Дверь", "Студия", Some(92.5), "Dm")
            );
        }
        for start in [0, 3, 4090, 4096, 8100, 11367, 11999] {
            let pcm = lib.preview(hit.path, hit.id, start, 1253, -20.).unwrap();
            assert_eq!((pcm.channels, pcm.rate), (2, 48000));
            let expected: Vec<_> = (start..(start + 1253).min(12000))
                .flat_map(|i| {
                    let v = signal(i as i32) as f32 / 32768. * 0.1;
                    [v, -v]
                })
                .collect();
            assert_eq!(pcm.interleaved.len(), expected.len());
            assert!(
                pcm.interleaved
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 1e-7)
            );
        }
    }
    assert_eq!(
        lib.search(Query {
            text: "дверь сту DM",
            ..Default::default()
        })
        .count(),
        1
    );
}

#[test]
fn preview_limits_and_bad_sources() {
    let (_dir, root, index) = fixture();
    let good = root.join("hot.wav");
    float_wav(&good, &[0., -4., 2., 0.5]);
    float_wav(&root.join("nan.wav"), &[f32::NAN]);
    fs::write(root.join("not.flac"), b"bad data").unwrap();
    let invalid = root.join("rate-zero.wav");
    wav(&invalid, 0);
    let mut bytes = fs::read(&invalid).unwrap();
    bytes[24..28].fill(0);
    fs::write(invalid, bytes).unwrap();
    let short = root.join("short.wav");
    wav(&short, 1);
    fs::OpenOptions::new()
        .write(true)
        .open(short)
        .unwrap()
        .set_len(160)
        .unwrap();
    let mut lib = Library::open(&index).unwrap();
    let report = scan(&mut lib, &root);
    assert_eq!((report.indexed, report.failed), (1, 4), "{report:?}");
    let hit = lib.search(Query::default()).next().unwrap();
    assert_eq!(hit.metadata.peaks, [0., 4., 2., 0.5]);
    let read = |start, n, db| lib.preview(&good, hit.id, start, n, db);
    let clip = read(0, 10, -20.).unwrap();
    assert_eq!(read(3, 1, -20.).unwrap().interleaved, [0.0125]);
    assert_eq!(clip.interleaved, [0., -0.1, 0.05, 0.0125]);
    assert!(
        read(0, 4, -12.)
            .unwrap()
            .interleaved
            .iter()
            .all(|v| v.abs() <= 0.251189)
    );
    for db in [f32::NAN, f32::INFINITY, -11.9, -97.] {
        assert!(read(0, 4, db).is_err());
    }
    for (start, n) in [(0, 0), (0, 441001), (4, 1), (u64::MAX, u32::MAX)] {
        assert!(read(start, n, -12.).is_err());
    }
}

#[test]
fn reopen_move_replace_remove_and_reconnect() {
    let (dir, root, index) = fixture();
    let path = root.join("Шум.wav");
    wav(&path, 1);
    let mut lib = Library::open(&index).unwrap();
    let first = scan(&mut lib, &root);
    assert_eq!((first.reused, first.indexed), (0, 1));
    let id = lib.search(Query::default()).next().unwrap().id.to_owned();
    assert_eq!(lib.set_notes(&id, favorite()).unwrap(), Notes::default());
    lib.save().unwrap();
    let mut lib = Library::open(&index).unwrap();
    let query = || Query {
        text: "ШУМ ша",
        tags: &["фоли", "ШАГ"],
        favorites_only: true,
    };
    assert_eq!(
        lib.search(query()).next().unwrap().notes.tags,
        ["фоли", "шаг"]
    );
    assert!(lib.preview(&path, &id, 0, 1, -24.).is_err());
    assert_eq!(scan(&mut lib, &root).reused, 1);
    let nested = root.join("moved");
    fs::create_dir(&nested).unwrap();
    let moved = nested.join("Шум.wav");
    fs::rename(&path, &moved).unwrap();
    wav(&path, 2);
    assert!(lib.preview(&path, &id, 0, 1, -24.).is_err());
    let job = lib
        .start_scan(vec![nested, root.clone(), root.clone()])
        .unwrap();
    assert_eq!(lib.apply(job).unwrap().indexed, 2);
    let hit = lib.search(query()).next().unwrap();
    assert_eq!((hit.path, hit.id), (moved.as_path(), id.as_str()));
    assert_eq!(lib.search(query()).count(), 1);
    assert_eq!(
        lib.search(Query {
            tags: &["ша"],
            ..Default::default()
        })
        .count(),
        0
    );
    assert!(lib.preview(&path, &id, 0, 1, -24.).is_err());
    let copy = root.join("copy.wav");
    fs::copy(&moved, &copy).unwrap();
    assert_eq!(scan(&mut lib, &root).reused, 2);
    assert_eq!(
        lib.search(Query {
            favorites_only: true,
            ..Default::default()
        })
        .count(),
        2
    );
    fs::remove_file(copy).unwrap();
    let backup = dir.path().join("backup.wav");
    fs::rename(&moved, &backup).unwrap();
    assert_eq!(scan(&mut lib, &root).removed, 2);
    lib.save().unwrap();
    let mut lib = Library::open(&index).unwrap();
    fs::rename(backup, &moved).unwrap();
    scan(&mut lib, &root);
    assert_eq!(lib.search(query()).count(), 1);
    let prev = lib.set_notes(&id, Notes::default()).unwrap();
    assert_eq!(lib.search(query()).count(), 0);
    lib.set_notes(&id, prev).unwrap();
    assert_eq!(lib.search(query()).count(), 1);
}

#[test]
fn selection_links_and_swapped_ancestors() {
    let (dir, root, index) = fixture();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    wav(&outside.join("other.wav"), 1);
    symlink(&outside, root.join("escape")).unwrap();
    symlink(&root, root.join("loop")).unwrap();
    symlink(outside.join("other.wav"), root.join("link.wav")).unwrap();
    fs::write(root.join("ignored.txt"), b"ignored").unwrap();
    let child = root.join("sub");
    fs::create_dir(&child).unwrap();
    let path = child.join("local.wav");
    wav(&path, 2);
    let mut lib = Library::open(&index).unwrap();
    let report = scan(&mut lib, &root);
    assert_eq!((report.indexed, report.failed), (1, 0));
    let id = lib.search(Query::default()).next().unwrap().id.to_owned();
    assert!(
        lib.preview(&outside.join("other.wav"), &id, 0, 5, -12.)
            .is_err()
    );
    for bad in [
        root.join("escape"),
        root.join("../outside"),
        root.join("missing"),
        PathBuf::from("relative"),
        PathBuf::from("/"),
    ] {
        let job = lib.start_scan(vec![bad]).unwrap();
        assert!(lib.apply(job).is_err());
        assert_eq!(lib.search(Query::default()).count(), 1);
    }
    let relocated = outside.join("real");
    fs::rename(&child, &relocated).unwrap();
    symlink(&relocated, &child).unwrap();
    assert!(lib.preview(&path, &id, 0, 5, -12.).is_err());
    assert_eq!(scan(&mut lib, &root).indexed, 0);
    let empty = lib.start_scan(vec![]).unwrap();
    assert_eq!(lib.apply(empty).unwrap().indexed, 0);
}

#[test]
fn cancelled_and_stale_jobs_cannot_publish() {
    let (_dir, root, index) = fixture();
    wav(&root.join("one.wav"), 1);
    let mut lib = Library::open(&index).unwrap();
    scan(&mut lib, &root);
    let id = lib.search(Query::default()).next().unwrap().id.to_owned();
    wav(&root.join("two.wav"), 2);
    let job = lib.start_scan(vec![root.clone()]).unwrap();
    while job.candidates() == 0 && !job.is_finished() {
        std::thread::yield_now();
    }
    job.cancel();
    assert_eq!(lib.apply(job).unwrap_err().kind(), ErrorKind::Interrupted);
    assert_eq!(lib.search(Query::default()).count(), 1);
    let stale = lib.start_scan(vec![]).unwrap();
    let latest = lib.start_scan(vec![root]).unwrap();
    assert!(lib.apply(stale).is_err());
    lib.set_notes(&id, favorite()).unwrap();
    assert_eq!(lib.apply(latest).unwrap().indexed, 2);
    assert_eq!(
        lib.search(Query {
            favorites_only: true,
            ..Default::default()
        })
        .count(),
        1
    );
}

#[test]
fn stale_writer_corruption_and_unrelated_destination() {
    let (_dir, root, index) = fixture();
    wav(&root.join("one.wav"), 1);
    let mut lib = Library::open(&index).unwrap();
    let mut stale = Library::open(&index).unwrap();
    scan(&mut lib, &root);
    lib.save().unwrap();
    assert!(stale.save().is_err());
    let mut stale = Library::open(&index).unwrap();
    let id = lib.search(Query::default()).next().unwrap().id.to_owned();
    lib.set_notes(&id, favorite()).unwrap();
    lib.save().unwrap();
    assert!(stale.save().is_err());
    let mut bytes = fs::read(&index).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&index, &bytes).unwrap();
    assert!(Library::open(&index).is_err());
    assert!(lib.save().is_err());
    assert_eq!(fs::read(&index).unwrap(), bytes);
    let other = root.join("one.wav");
    let audio = fs::read(&other).unwrap();
    assert!(Library::open(&other).is_err());
    assert_eq!(fs::read(other).unwrap(), audio);
}

#[test]
fn edit_with_restored_mtime_and_deselect_a_root() {
    let (dir, root, index) = fixture();
    let second = dir.path().canonicalize().unwrap().join("second");
    fs::create_dir(&second).unwrap();
    let a = root.join("hit.wav");
    let b = second.join("hit.wav");
    wav(&a, 11);
    wav(&b, 22);
    let mut lib = Library::open(&index).unwrap();
    let both = || vec![root.clone(), second.clone()];
    let job = lib.start_scan(both()).unwrap();
    assert_eq!(lib.apply(job).unwrap().indexed, 2);
    let id = |lib: &Library, path: &Path| {
        lib.search(Query::default())
            .find(|h| h.path == path)
            .unwrap()
            .id
            .to_owned()
    };
    let old = id(&lib, &a);
    let other = id(&lib, &b);
    lib.set_notes(&old, favorite()).unwrap();
    let stamp = fs::metadata(&a).unwrap().modified().unwrap();
    wav(&a, 33);
    fs::File::options()
        .write(true)
        .open(&a)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    let job = lib.start_scan(both()).unwrap();
    assert_eq!(lib.apply(job).unwrap().reused, 1);
    assert_ne!(id(&lib, &a), old);
    assert_eq!(
        lib.search(Query {
            favorites_only: true,
            ..Default::default()
        })
        .count(),
        0
    );
    assert_eq!(scan(&mut lib, &root).removed, 1);
    assert!(lib.preview(&b, &other, 0, 10, -18.).is_err());
    let current = id(&lib, &a);
    assert!(
        lib.set_notes(
            &current,
            Notes {
                tags: vec![" ".into()],
                favorite: true
            }
        )
        .is_err()
    );
    assert!(!lib.search(Query::default()).next().unwrap().notes.favorite);
}
