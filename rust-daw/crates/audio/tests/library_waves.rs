#![cfg(unix)]
use daw_lab_audio::library::{BLOCK_FRAMES, Column, Library, MinMax, Query, WaveCache};
use hound::{SampleFormat, WavSpec, WavWriter};
use std::cell::Cell;
use std::fs;
use std::io::ErrorKind;
use std::ops::Range;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Fixture {
    _tmp: tempfile::TempDir,
    bank: PathBuf,
    waves: PathBuf,
    index: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let bank = base.join("bank");
        let waves = base.join("waves");
        fs::create_dir(&bank).unwrap();
        fs::create_dir(&waves).unwrap();
        Self {
            _tmp: tmp,
            bank,
            waves,
            index: base.join("index"),
        }
    }

    fn cache(&self) -> WaveCache {
        WaveCache::new(&self.waves, 4_000_000).unwrap()
    }

    fn scan(&self) -> Library {
        let mut lib = Library::open(&self.index).unwrap();
        let job = lib.start_scan(vec![self.bank.clone()]).unwrap();
        let report = lib.apply(job).unwrap();
        assert_eq!(report.failed, 0, "{report:?}");
        lib
    }

    fn files(&self) -> Vec<PathBuf> {
        fs::read_dir(&self.waves)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect()
    }
}

// Alternating strictly positive and strictly negative channels expose zero
// padding, cross-channel merging and accidental use of the playback gain.
fn wav(path: &Path, channels: u16, frames: usize, seed: usize) -> Vec<f32> {
    let spec = WavSpec {
        channels,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec).unwrap();
    let mut pcm = vec![];
    for frame in 0..frames {
        for c in 0..channels as usize {
            let v = ((frame * (c + 13) + seed) % 31000 + 1) as i16;
            let sample = if c % 2 == 0 { v } else { -v };
            writer.write_sample(sample).unwrap();
            pcm.push(sample as f32 / 32768.);
        }
    }
    writer.finalize().unwrap();
    pcm
}

fn verify(cols: &[Column], pcm: &[f32], channels: usize, range: Range<u64>, width: u64) {
    let mut pos = range.start;
    for col in cols {
        let end = pos.saturating_add(width).min(range.end);
        assert!(pos < end);
        assert_eq!(col.range, pos..end);
        assert_eq!(col.channels.len(), channels);
        for c in 0..channels {
            let mut values = (pos..end).map(|i| pcm[i as usize * channels + c]);
            let first = values.next().unwrap();
            let (min, max) = values.fold((first, first), |(lo, hi), x| (lo.min(x), hi.max(x)));
            assert_eq!(col.channels[c], MinMax { min, max }, "{pos}..{end} ch={c}");
        }
        pos = end;
    }
    assert_eq!(pos, range.end);
}

#[test]
fn channels_pyramid_and_partial_tail_match_direct_pcm() {
    for (channels, n) in [(1, 1), (2, 255), (1, 256), (2, 257), (4, 16385), (6, 19989)] {
        let f = Fixture::new();
        let path = f.bank.join("take.wav");
        let pcm = wav(&path, channels, n, 127);
        let lib = f.scan();
        let hit = lib.search(Query::default()).next().unwrap();
        let cache = f.cache();
        let (w, reused) = cache.prepare(&lib, &path, hit.id, &|| false).unwrap();
        assert!(!reused);
        assert_eq!(
            (w.id(), w.rate(), w.channels(), w.frames()),
            (hit.id.to_owned(), 48000, channels as usize, n as u64)
        );
        let expected = 88 + (n as u64).div_ceil(BLOCK_FRAMES) * channels as u64 * 8;
        assert_eq!(fs::metadata(&f.files()[0]).unwrap().len(), expected);
        for width in [
            1,
            3,
            127,
            255,
            256,
            257,
            513,
            1057,
            2048,
            4096,
            16400,
            u64::MAX,
        ] {
            for start in [0, 1, 123, 256, 511, 4095, w.frames() - 1] {
                if start >= w.frames() {
                    continue;
                }
                let end = w
                    .frames()
                    .min(start + 8000u64.saturating_mul(width).min(w.frames()));
                let cols = lib
                    .wave_columns(&path, &w, start..end, width, &|| false)
                    .unwrap();
                verify(&cols, &pcm, w.channels(), start..end, width);
            }
        }
        fs::remove_file(&path).unwrap();
        let offline = cache.load(hit.id, &|| false).unwrap();
        for width in [256, 512, 2048, 16384, u64::MAX] {
            let cols = offline.columns(0..w.frames(), width, &|| false).unwrap();
            verify(&cols, &pcm, w.channels(), 0..w.frames(), width);
        }
        if n > 1 {
            assert_eq!(
                offline
                    .columns(1..w.frames(), 256, &|| false)
                    .unwrap_err()
                    .kind(),
                ErrorKind::Unsupported
            );
        }
    }
}

#[test]
fn flac_zoom_around_packet_boundaries() {
    let f = Fixture::new();
    let src = f.bank.join("clean.wav");
    let path = f.bank.join("take.flac");
    let pcm = wav(&src, 2, 56789, 217);
    assert!(
        Command::new("flac")
            .args(["--silent", "--blocksize=4096", "-o"])
            .arg(&path)
            .arg(&src)
            .status()
            .unwrap()
            .success()
    );
    fs::remove_file(src).unwrap();
    let lib = f.scan();
    let hit = lib.search(Query::default()).next().unwrap();
    let (w, _) = f.cache().prepare(&lib, &path, hit.id, &|| false).unwrap();
    for (range, width) in [
        (4090..4101, 1),
        (4095..23987, 1003),
        (0..56789, 2039),
        (8192..56789, 4096),
        (54050..56789, 1031),
    ] {
        let cols = lib
            .wave_columns(&path, &w, range.clone(), width, &|| false)
            .unwrap();
        verify(&cols, &pcm, 2, range, width);
    }
}

#[test]
fn hundreds_of_directories_aliases_paging_and_disconnected_search() {
    let f = Fixture::new();
    let first = f.bank.join("first.wav");
    let pcm = wav(&first, 1, 513, 0);
    for i in 0..240 {
        let dir = f.bank.join(format!("роль-{i:03}"));
        fs::create_dir(&dir).unwrap();
        fs::hard_link(&first, dir.join("дубль.wav")).unwrap();
    }
    symlink(&first, f.bank.join("skip.wav")).unwrap();
    let copy = f.bank.join("copy.wav");
    fs::copy(&first, &copy).unwrap();
    let mut lib = f.scan();
    let id = lib.search(Query::default()).next().unwrap().id.to_owned();
    let cache = f.cache();
    let (wave, _) = cache.prepare(&lib, &first, &id, &|| false).unwrap();
    for alias in [copy, f.bank.join("роль-137/дубль.wav")] {
        assert!(cache.prepare(&lib, &alias, &id, &|| false).unwrap().1);
        let cols = lib
            .wave_columns(&alias, &wave, 1..513, 123, &|| false)
            .unwrap();
        verify(&cols, &pcm, 1, 1..513, 123);
    }
    assert_eq!(f.files().len(), 1);
    lib.save().unwrap();
    fs::rename(&f.bank, f.bank.with_file_name("offline")).unwrap();
    let lib = Library::open(&f.index).unwrap();
    assert_eq!(lib.search(Query::default()).count(), 242);
    let query = Query {
        text: "ДУБЛЬ роль-",
        ..Default::default()
    };
    let hits: Vec<_> = lib.search(query).skip(137).take(7).collect();
    assert_eq!(hits.len(), 7);
    assert!(hits[0].path.ends_with("роль-137/дубль.wav"));
    assert!(cache.prepare(&lib, hits[0].path, &id, &|| false).is_err());
    let saved = cache.load(&id, &|| false).unwrap();
    verify(
        &saved.columns(0..513, 256, &|| false).unwrap(),
        &pcm,
        1,
        0..513,
        256,
    );
}

#[test]
fn replaced_truncated_and_redirected_audio_never_serves_old_peaks() {
    let f = Fixture::new();
    let path = f.bank.join("same.wav");
    wav(&path, 2, 1024, 3);
    let lib = f.scan();
    let id = lib.search(Query::default()).next().unwrap().id;
    let cache = f.cache();
    let (old, _) = cache.prepare(&lib, &path, id, &|| false).unwrap();
    let stamp = fs::metadata(&path).unwrap().modified().unwrap();
    let replacement = f.bank.with_file_name("new.wav");
    let pcm = wav(&replacement, 2, 1024, 911);
    fs::File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert!(cache.prepare(&lib, &path, id, &|| false).is_err());
    assert!(
        lib.wave_columns(&path, &old, 0..1024, 256, &|| false)
            .is_err()
    );
    let fresh = f.scan();
    let newid = fresh.search(Query::default()).next().unwrap().id;
    assert_ne!(id, newid);
    assert!(
        fresh
            .wave_columns(&path, &old, 0..1024, 256, &|| false)
            .is_err()
    );
    let (new, reused) = cache.prepare(&fresh, &path, newid, &|| false).unwrap();
    assert!(!reused);
    verify(
        &new.columns(0..1024, 256, &|| false).unwrap(),
        &pcm,
        2,
        0..1024,
        256,
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(60)
        .unwrap();
    assert!(cache.prepare(&fresh, &path, newid, &|| false).is_err());
    assert!(
        fresh
            .wave_columns(&path, &new, 0..100, 1, &|| false)
            .is_err()
    );
    fs::rename(&path, &replacement).unwrap();
    symlink(&replacement, &path).unwrap();
    assert!(cache.prepare(&fresh, &path, newid, &|| false).is_err());
    assert_eq!(f.files().len(), 2);
}

#[test]
fn cache_identity_length_integrity_links_and_byte_quota() {
    let f = Fixture::new();
    let a = f.bank.join("a.wav");
    let b = f.bank.join("b.wav");
    wav(&a, 1, 257, 1);
    wav(&b, 1, 257, 2);
    let lib = f.scan();
    let mut hits = lib.search(Query::default());
    let first = hits.next().unwrap();
    let second = hits.next().unwrap();
    let cache = WaveCache::new(&f.waves, 104).unwrap();
    cache.prepare(&lib, &a, first.id, &|| false).unwrap();
    assert!(cache.prepare(&lib, &b, second.id, &|| false).is_err());
    let path = f.files().pop().unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes.len(), 104);
    assert!(
        WaveCache::new(&f.waves, 103)
            .unwrap()
            .load(first.id, &|| false)
            .is_err()
    );
    assert!(cache.load("../index", &|| false).is_err());
    for end in [0, 5, 55, 56, 76, 103] {
        fs::write(&path, &bytes[..end]).unwrap();
        assert!(cache.load(first.id, &|| false).is_err());
        assert!(cache.prepare(&lib, &a, first.id, &|| false).is_err());
    }
    for i in [0, 13, 57, 103] {
        let mut damaged = bytes.clone();
        damaged[i] ^= 1;
        fs::write(&path, &damaged).unwrap();
        assert!(cache.load(first.id, &|| false).is_err());
    }
    let mut huge = bytes.clone();
    huge[40..48].fill(255);
    fs::write(&path, huge).unwrap();
    assert!(cache.load(first.id, &|| false).is_err());
    let other = f.waves.join(format!("{}.dlwave", second.id));
    fs::write(&other, &bytes).unwrap();
    assert!(cache.load(second.id, &|| false).is_err());
    fs::remove_file(&path).unwrap();
    symlink(&other, &path).unwrap();
    assert!(cache.load(first.id, &|| false).is_err());
    assert_eq!(fs::read(other).unwrap(), bytes);
}

#[test]
fn cancellation_during_decode_publication_load_and_zoom() {
    let f = Fixture::new();
    let path = f.bank.join("big.wav");
    wav(&path, 2, 280000, 37);
    let lib = f.scan();
    let id = lib.search(Query::default()).next().unwrap().id;
    let cache = f.cache();
    let calls = Cell::new(0);
    let stopped = cache.prepare(&lib, &path, id, &|| {
        calls.set(calls.get() + 1);
        calls.get() > 30
    });
    assert_eq!(stopped.err().unwrap().kind(), ErrorKind::Interrupted);
    assert!(f.files().is_empty());
    let stopped = cache.prepare(&lib, &path, id, &|| !f.files().is_empty());
    assert_eq!(stopped.err().unwrap().kind(), ErrorKind::Interrupted);
    assert!(f.files().is_empty());
    let (w, _) = cache.prepare(&lib, &path, id, &|| false).unwrap();
    calls.set(0);
    assert_eq!(
        cache
            .load(id, &|| {
                calls.set(calls.get() + 1);
                calls.get() > 2
            })
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Interrupted
    );
    assert_eq!(
        w.columns(0..w.frames(), 256, &|| true).unwrap_err().kind(),
        ErrorKind::Interrupted
    );
    for (range, width) in [(0..0, 1), (0..1, 0), (0..u64::MAX, 2), (0..8193, 1)] {
        assert!(w.columns(range, width, &|| false).is_err());
    }
    assert!(cache.load(id, &|| false).is_ok());
}

#[test]
fn replacing_a_source_before_publication_discards_the_temporary_file() {
    let f = Fixture::new();
    let path = f.bank.join("take.wav");
    wav(&path, 1, 2000, 0);
    let lib = f.scan();
    let id = lib.search(Query::default()).next().unwrap().id;
    let replacement = f.bank.with_file_name("new.wav");
    wav(&replacement, 1, 2000, 1000);
    let swapped = Cell::new(false);
    let result = f.cache().prepare(&lib, &path, id, &|| {
        if !swapped.get() && !f.files().is_empty() {
            fs::rename(&replacement, &path).unwrap();
            swapped.set(true);
        }
        false
    });
    assert!(swapped.get() && result.is_err());
    assert!(f.files().is_empty());
}

#[test]
fn offline_source_catches_replaced_file_and_linked_parent() {
    use daw_lab_audio::library::SourceVersion;
    let fixture = Fixture::new();
    let parent = &fixture.bank;
    let path = parent.join("audio.wav");
    fs::write(&path, "1234").unwrap();
    let (fd, version) = SourceVersion::open(&path).unwrap();
    version.verify().unwrap();
    let replacement = parent.join("other.wav");
    fs::write(&replacement, "4321").unwrap();
    fs::File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_modified(fd.metadata().unwrap().modified().unwrap())
        .unwrap();
    fs::rename(replacement, &path).unwrap();
    assert!(version.verify().is_err());
    let (_new_file, new_version) = SourceVersion::open(&path).unwrap();
    new_version.verify().unwrap();
    let renamed = parent.with_file_name("linked");
    fs::rename(parent, &renamed).unwrap();
    symlink(renamed, parent).unwrap();
    assert!(new_version.verify().is_err());
    assert!(SourceVersion::open(&path).is_err());
    assert!(SourceVersion::open(Path::new("/")).is_err());
}
