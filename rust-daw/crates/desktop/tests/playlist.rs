// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

fn fixture() -> TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("interchange/Studio/audiofiles");
    fs::create_dir_all(&dir).unwrap();
    let mut wav = hound::WavWriter::create(
        dir.join("recording.wav"),
        hound::WavSpec {
            sample_rate: 48000,
            channels: 2,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..9000 {
        wav.write_sample(8192_i16).unwrap();
        wav.write_sample(-4096_i16).unwrap();
    }
    wav.finalize().unwrap();
    fs::write(tmp.path().join("Studio.ardour"),r#"<Session version="7003" name="Studio" sample-rate="48000">
<Config/><TempoMap superclocks-per-second="282240000"/>
<Sources><Source id="a" name="recording.wav" channel="1" type="audio" gain="0.5"/>
<Source id="b" name="recording.wav" channel="0" type="audio" gain="2"/></Sources>
<Routes><Route name="Реплика" id="r" audio-playlist="pl"><PresentationInfo order="1" flags="AudioTrack"/>
<Controllable name="mute" value="1"/><Processor type="unknown"/></Route></Routes>
<Playlists><Playlist id="pl">
<Region name="дубль" id="1" type="audio" channels="2" source-0="a" source-1="b" length="a48168960@a11760"
 start="a5880" scale-amplitude="-0.5" fade-in-active="0" fade-out-active="0"/>
<Region name="заглушено" id="2" type="audio" channels="2" source-0="a" source-1="b"
 length="a23520000@a35280" start="a0" muted="1" layering-index="1"/></Playlist></Playlists>
<Extra><Unknown/></Extra></Session>"#).unwrap();
    tmp
}

fn run(folder: &Path, args: &[&str], success: bool) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_daw-lab"))
        .current_dir(folder)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{args:?} {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

const CMD: &[&str] = &[
    "--render-playlist",
    "Studio.ardour",
    "r",
    "--out",
    "result.wav",
];

#[test]
fn raw_stereo_order_polarity_silence_seek_and_no_clobber() {
    let tmp = fixture();
    let dir = tmp.path();
    let file = dir.join("Studio.ardour");
    let original = fs::read(&file).unwrap();
    let meta: serde_json::Value =
        serde_json::from_str(&run(dir, &["--list-playlists", "Studio.ardour"], true)).unwrap();
    assert_eq!(meta["tracks"][0]["id"], "r");
    assert_eq!(meta["tracks"][0]["name"], "Реплика");
    assert_eq!(meta["tracks"][0]["regions"], 2);
    assert_eq!(meta["tracks"][0]["muted"], true);
    let read = |name: &str| {
        let mut wav = hound::WavReader::open(dir.join(name)).unwrap();
        assert_eq!(wav.spec().channels, 2);
        assert_eq!(wav.spec().sample_rate, 48000);
        wav.samples::<f32>().collect::<Result<Vec<_>, _>>().unwrap()
    };
    run(dir, CMD, true);
    let audio = read("result.wav");
    assert_eq!(audio.len(), 2 * (8192 + 2));
    assert_eq!(&audio[..4], &[0.; 4]);
    assert!(
        audio[4..]
            .as_chunks::<2>()
            .0
            .iter()
            .all(|&c| c == [0.03125, -0.25])
    );
    run(dir, CMD, false);
    assert_eq!(read("result.wav"), audio);
    run(
        dir,
        &[
            "--render-playlist",
            "Studio.ardour",
            "r",
            "--out",
            "end.wav",
            "--range",
            "8193",
            "8195",
        ],
        true,
    );
    assert_eq!(read("end.wav"), [0.03125, -0.25, 0., 0.]);
    assert_eq!(original, fs::read(file).unwrap());
}

#[test]
fn refuse_unrepresentable_audio_and_incomplete_recovery() {
    let tmp = fixture();
    let dir = tmp.path();
    let file = dir.join("Studio.ardour");
    let original = fs::read_to_string(&file).unwrap();
    for (from, to) in [
        ("start=\"a5880\"", "start=\"a5881\""),
        ("name=\"recording.wav\"", "name=\"../recording.wav\""),
        (
            "fade-out-active=\"0\"/>",
            "fade-out-active=\"0\"><RegionFXPlugin/></Region>",
        ),
        ("scale-amplitude=\"-0.5\"", "scale-amplitude=\"NaN\""),
        ("source-1=\"b\"", "source-1=\"missing\""),
        ("a48168960@a11760", "a58168920@a11760"),
    ] {
        let changed = original.replace(from, to);
        assert_ne!(original, changed);
        fs::write(&file, &changed).unwrap();
        run(dir, CMD, false);
        assert_eq!(fs::read_to_string(&file).unwrap(), changed);
        assert!(!dir.join("result.wav").exists());
    }
    fs::write(&file, &original).unwrap();
    for range in [
        ["-1", "200"],
        ["12", "12"],
        ["4", "2"],
        ["0", "9223372036854775807"],
    ] {
        run(
            dir,
            &[CMD, &["--range", range[0], range[1]]].concat(),
            false,
        );
    }
    fs::write(dir.join("Studio.pending"), "pending").unwrap();
    run(dir, CMD, false);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
}
