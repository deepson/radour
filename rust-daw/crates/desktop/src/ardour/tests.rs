// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Audio, Session, model::Change};
use std::fs;
use tempfile::TempDir;

const XML: &str = r#"<Session version="7003" name="Studio &amp; Lab" sample-rate="48000">
<Config/><TempoMap superclocks-per-second="282240000"/>
<Sources><Source id="a" name="stereo.wav" channel="1" type="audio" gain="0.5"/></Sources>
<Routes>
<Route name="Muted" id="R2" audio-playlist="P2"><PresentationInfo order="2" flags="AudioTrack,Hidden"/><Controllable name="mute" value="1"/></Route>
<Route name="Voice" id="R1" audio-playlist="P1"><PresentationInfo order="1" flags="AudioTrack" color="4294967295"/><Processor type="vst3"><Opaque state="a&amp;b"/></Processor></Route>
</Routes>
<Playlists><Playlist id="P2"/>
<Playlist id="P1"><Region id="64" muted="0" name="Фраза" start="a5880" length="a17640@a11760" channels="1" source-0="a" scale-amplitude="1" type="audio"/></Playlist>
<Playlist id="inactive"><Region type="audio" scale-amplitude="1"/></Playlist></Playlists>
<Extra><!--preserve--><Future version="29" /></Extra></Session>"#;

pub(super) fn fixture() -> (TempDir, Session) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Studio");
    let audio = dir.join("interchange/Studio/audiofiles");
    fs::create_dir_all(&audio).unwrap();
    let mut wav = hound::WavWriter::create(
        audio.join("stereo.wav"),
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for x in [0i16, 16384, -8192, 4096] {
        wav.write_sample(777i16).unwrap();
        wav.write_sample(x).unwrap();
    }
    wav.finalize().unwrap();
    let file = dir.join("Studio.ardour");
    fs::write(&file, XML).unwrap();
    fs::write(dir.join("Studio.pending"), "recovery").unwrap();
    fs::create_dir(dir.join("plugins")).unwrap();
    fs::write(dir.join("plugins/data"), [0, 1, 128, 255]).unwrap();
    let s = Session::open(&file).unwrap();
    (tmp, s)
}

#[test]
fn active_playlists_clock_and_nonzero_source_channel() {
    let (_tmp, mut s) = fixture();
    assert_eq!(s.name, "Studio & Lab");
    assert_eq!(s.tracks[0].name, "Voice");
    assert!(s.tracks[1].muted && s.tracks[1].hidden);
    assert_eq!(s.regions.len(), 1);
    let r = &s.regions[0];
    assert_eq!((s.start(r), r.offset, r.frames), (2, 1, 3));
    let a = Audio::load(&s);
    assert_eq!(a.missing, 0);
    assert_eq!(&*a.mix(&s, None).unwrap(), &[0., 0., 0.25, -0.125, 0.0625]);
    s.edit(0, Change::Gain(6)).unwrap();
    let g = s.regions[0].state.gain;
    assert!((a.mix(&s, None).unwrap()[2] - 0.25 * g).abs() < 1e-6);
    s.edit(0, Change::Mute(true)).unwrap();
    assert!(a.mix(&s, None).is_err());
    assert_eq!(s.history(false), Some(0));
    assert_eq!(s.history(false), Some(0));
    assert!(!s.dirty());
    assert_eq!(s.patched(), XML);
    s.history(true);
    assert_eq!(s.regions[0].state.gain, g);
    s.edit(0, Change::Nudge(10)).unwrap();
    assert_eq!(s.start(&s.regions[0]), 482);
    assert!(s.history(true).is_none());
}
#[test]
fn independent_saved_version_preserves_opaque_bytes_and_skips_recovery() {
    let (tmp, mut s) = fixture();
    assert!(s.recovery);
    s.edit(0, Change::Mute(true)).unwrap();
    s.edit(0, Change::Nudge(10)).unwrap();
    let copy = s.save_copy(tmp.path()).unwrap();
    let other = s.save_copy(tmp.path()).unwrap();
    assert_ne!(copy, other);
    assert_eq!(
        fs::read_to_string(&copy).unwrap(),
        XML.replace("muted=\"0\"", "muted=\"1\"")
            .replace("@a11760", "@a2834160")
    );
    assert_eq!(fs::read_to_string(&s.file).unwrap(), XML);
    assert_eq!(
        fs::read_to_string(s.file.with_extension("pending")).unwrap(),
        "recovery"
    );
    assert!(!copy.with_extension("pending").exists());
    assert_eq!(
        fs::read(copy.parent().unwrap().join("plugins/data")).unwrap(),
        [0, 1, 128, 255]
    );
    s.mark_saved();
    assert!(!s.dirty());
    s.history(false);
    assert!(s.dirty());
    fs::rename(s.file.parent().unwrap(), tmp.path().join("moved")).unwrap();
    assert_eq!(Audio::load(&Session::open(&copy).unwrap()).missing, 0);
}
#[test]
fn refuses_unsafe_paths_unsupported_positions_stale_source_and_locked_edits() {
    let (tmp, mut s) = fixture();
    assert!(s.save_copy(s.file.parent().unwrap()).is_err());
    assert!(s.edit(0, Change::Nudge(-10)).is_err());
    assert!(s.edit(0, Change::Gain(25)).is_err());
    assert!(!s.dirty());
    for bad in [
        XML.replace("stereo.wav", "../bad.wav"),
        XML.replace("@a11760", "@b8"),
        XML.replace("a17640", "a18446744073709551615"),
        XML.replace("scale-amplitude=\"1\"", "scale-amplitude=\"NaN\""),
    ] {
        fs::write(&s.file, bad).unwrap();
        assert!(Session::open(&s.file).is_err())
    }
    fs::write(&s.file, XML.replace("muted=", "locked=\"1\" muted=")).unwrap();
    assert!(s.save_copy(tmp.path()).is_err());
    let mut locked = Session::open(&s.file).unwrap();
    assert!(locked.edit(0, Change::Gain(1)).is_err());
    assert!(locked.edit(0, Change::Mute(true)).is_err());
}
#[cfg(unix)]
#[test]
fn refuses_linked_assets_and_cleans_incomplete_destination() {
    let (tmp, s) = fixture();
    std::os::unix::fs::symlink(&s.file, s.file.parent().unwrap().join("plugins/linked")).unwrap();
    assert!(s.save_copy(tmp.path()).is_err());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "synthetic native fixture only, see tools/lab/engine/test_timeline.py"]
fn native_fixture_round_trip() {
    use std::path::PathBuf;
    let base = PathBuf::from(std::env::var_os("LAB_TIMELINE_FIXTURE").unwrap());
    let mut s = Session::open(&base.join("Base/Base.ardour")).unwrap();
    let a = Audio::load(&s);
    assert_eq!(
        (s.rate, s.tracks.len(), s.regions.len(), a.missing),
        (48000, 1, 1, 0)
    );
    assert_eq!(a.mix(&s, None).unwrap().len(), 96037);
    s.edit(0, Change::Gain(-6)).unwrap();
    s.edit(0, Change::Nudge(10)).unwrap();
    let path = s.save_copy(&base.join("edits")).unwrap();
    let again = Session::open(&path).unwrap();
    assert_eq!(again.start(&again.regions[0]), 480);
    assert_eq!(again.regions[0].state.gain, s.regions[0].state.gain);
    assert_eq!(
        Audio::load(&again).mix(&again, None).unwrap(),
        a.mix(&s, None).unwrap()
    );
}

#[test]
#[ignore = "requires synthetic session and native DAW Lab host, see tools/lab/engine/test_timeline.py"]
fn native_take_round_trip() {
    use daw_control::engine::{Engine, copy_session};
    use std::path::PathBuf;
    let root = PathBuf::from(std::env::var_os("LAB_TIMELINE_FIXTURE").unwrap());
    let host = PathBuf::from(std::env::var_os("LAB_ENGINE").unwrap());
    let s = Session::open(&root.join("Base/Base.ardour")).unwrap();
    let output = root.join("native");
    let file = root.join("voice.wav");
    let now = std::time::Instant::now();
    let copy = super::take::append(s.clone(), 16939, &file, &output, &host).unwrap();
    eprintln!("take.copy_import_reopen_ms={}", now.elapsed().as_millis());
    assert_eq!(copy.session.tracks.len(), 2);
    let voice = &copy.session.regions[copy.index];
    assert_eq!(voice.frames, 92160);
    assert_eq!(copy.session.start(voice), 16939);
    let work = tempfile::tempdir().unwrap();
    let path = copy_session(&copy.session.file, work.path()).unwrap();
    let mut engine = Engine::open(&host, &path).unwrap();
    let state = engine.snapshot().unwrap();
    let end = std::env::var("LAB_TIMELINE_END")
        .unwrap()
        .parse::<i64>()
        .unwrap();
    assert_eq!(state.session.end, end);
    assert_eq!(engine.regions(&state.version).unwrap().len(), 2);
    assert!(engine.append_take(&state.version).is_err());
    engine.seek(&state.version, 16939).unwrap();
    assert!(engine.play(&state.version).unwrap().rolling);
    engine.stop().unwrap();
    engine.close().unwrap();
    // Reject invalid input and leave no partial version.
    let bad = root.join("bad.wav");
    fs::write(&bad, b"unreadable").unwrap();
    assert!(super::take::append(s, 0, &bad, &output, &host).is_err());
    assert_eq!(fs::read_dir(output).unwrap().count(), 1);
}
