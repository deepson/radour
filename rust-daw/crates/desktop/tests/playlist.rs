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

#[test]
fn report_and_compare_two_overlapping_takes_without_mutating_the_project() {
    let tmp = fixture();
    let dir = tmp.path();
    let source = dir.join("interchange/Studio/audiofiles/recording.wav");
    let file = dir.join("Studio.ardour");
    let xml=fs::read_to_string(&file).unwrap()
        .replace("a48168960@a11760","a282240000@a11760")
        .replace("a23520000@a35280","a479808000@a35280")
        .replace("muted=\"1\" layering-index", "muted=\"1\" fade-in-active=\"0\" fade-out-active=\"0\" scale-amplitude=\"0.25\" layering-index")
        .replace("start=\"a5880\"", "start=\"a0\"");
    fs::write(&file, &xml).unwrap();
    let mut wav = hound::WavWriter::create(
        &source,
        hound::WavSpec {
            sample_rate: 48000,
            channels: 2,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .unwrap();
    for n in 0..81600 {
        let v = (std::f32::consts::TAU * ((n % 48) as f32 / 48.)).sin() * 0.8;
        wav.write_sample(v).unwrap();
        wav.write_sample(-v * 0.5).unwrap();
    }
    wav.finalize().unwrap();
    let original = fs::read(&source).unwrap();
    let query =
        |args: &[&str]| serde_json::from_str::<serde_json::Value>(&run(dir, args, true)).unwrap();
    let list = query(&["--list-takes", "Studio.ardour", "r"]);
    assert_eq!(list["regions"][1]["id"], "2");
    assert_eq!(list["regions"][1]["muted"], true);
    let measure = [
        "--analyze-playlist",
        "Studio.ardour",
        "r",
        "--range",
        "2",
        "48002",
    ];
    let result = query(&measure);
    assert_eq!(result["levels"]["frames"], 48000);
    assert!(result["levels"]["true_peak_dbtp"].as_f64().unwrap() > -2.);
    assert!(result["levels"]["integrated_lufs"].is_number());
    assert_eq!(
        query(&[&measure[..], &["--layout", "F,F"]].concat())["levels"],
        result["levels"]
    );
    for layout in ["F", "LFE,LFE", "F,?", "F,S,S"] {
        run(dir, &[&measure[..], &["--layout", layout]].concat(), false);
    }
    let one = query(&[
        "--analyze-playlist",
        "Studio.ardour",
        "r",
        "--range",
        "14",
        "15",
    ]);
    assert!(one["levels"]["integrated_lufs"].is_null());
    assert!(one["levels"]["sample_peak_dbfs"].is_number());
    let compare = [
        "--compare-takes",
        "Studio.ardour",
        "1",
        "2",
        "--fps",
        "60/1",
        "--ceiling",
        "-15",
    ];
    let preview = query(&compare);
    assert!(preview["audition"].is_null());
    assert_eq!(preview["plan"]["delta_samples"], 33600);
    assert_eq!(preview["plan"]["delta_video_frames"], 42);
    assert_eq!(preview["plan"]["change"], "longer");
    assert_eq!(preview["verification"]["ceiling_met"], true);
    assert!(
        preview["verification"]["residual_lu"]
            .as_f64()
            .unwrap()
            .abs()
            < 0.02
    );
    let args = [&compare[..], &["--out", "pair.wav"]].concat();
    let saved = query(&args);
    assert_eq!(saved["plan"], preview["plan"]);
    assert_eq!(saved["audition"]["start_b"], 72000);
    let audio = dir.join("pair.wav");
    let mut pcm = hound::WavReader::open(&audio).unwrap();
    assert_eq!(pcm.duration(), 153600);
    let data: Vec<_> = pcm.samples::<f32>().map(Result::unwrap).collect();
    assert!(data[96000..144000].iter().all(|&x| x == 0.));
    // Both are audible in isolation despite track and region mute. The first
    // has inverted polarity. A gain decision may not change either polarity.
    for i in [12, 9612, 47964] {
        assert!(data[2 * i + 1] < -0.17 && data[2 * i + 1] >= -0.178);
        assert!(data[144000 + 2 * i + 1] > 0.17 && data[144000 + 2 * i + 1] <= 0.178);
    }
    let pair = fs::read(&audio).unwrap();
    run(dir, &args, false);
    assert_eq!(pair, fs::read(audio).unwrap());
    assert_eq!(original, fs::read(source).unwrap());
    assert_eq!(fs::read_to_string(file).unwrap(), xml);
}

#[test]
fn no_audition_when_takes_are_too_short_or_selection_is_ambiguous() {
    let tmp = fixture();
    let dir = tmp.path();
    for (a, b, fps) in [
        ("1", "1", "60"),
        ("1", "2", "60/0"),
        ("1", "2", "60"),
        ("x", "2", "25"),
    ] {
        run(
            dir,
            &[
                "--compare-takes",
                "Studio.ardour",
                a,
                b,
                "--fps",
                fps,
                "--out",
                "ab.wav",
            ],
            false,
        );
        assert!(!dir.join("ab.wav").exists());
    }
}
