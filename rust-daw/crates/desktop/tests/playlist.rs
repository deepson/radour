// SPDX-License-Identifier: GPL-3.0-or-later
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

fn fixture() -> TempDir {
    fixture_with_pulse(None)
}

fn fixture_with_pulse(pulse: Option<usize>) -> TempDir {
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
    for i in 0..9000 {
        let scale = if pulse == Some(i) { 2 } else { 1 };
        wav.write_sample(8192_i16 * scale).unwrap();
        wav.write_sample(-4096_i16 * scale).unwrap();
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

fn invoke(folder: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_daw-lab"))
        .current_dir(folder)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .args(args)
        .output()
        .unwrap()
}

fn run(folder: &Path, args: &[&str], success: bool) -> String {
    let out = invoke(folder, args);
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
    let render = [
        &CMD[..4],
        &[
            "loud.wav",
            "--range",
            "2",
            "48002",
            "--normalize",
            "-23",
            "--ceiling",
            "-1",
            "--format",
            "s16",
            "--tpdf-seed",
            "15",
            "--bwf",
        ],
    ]
    .concat();
    let gain = query(&render);
    let normalized = &gain["normalization"];
    assert_eq!(normalized["plan"]["before"], result["levels"]);
    assert_eq!(normalized["float_verification"]["outcome"], "target_met");
    assert_eq!(normalized["encoded_target_met"], true);
    assert!(normalized["encoded_headroom_db"].as_f64().unwrap() > 0.);
    let mut check = daw_lab_audio::loudness::LoudnessMeter::new(48000, 2).unwrap();
    let mut encoded = hound::WavReader::open(dir.join("loud.wav")).unwrap();
    let data: Vec<_> = encoded
        .samples::<i16>()
        .map(|s| f32::from(s.unwrap()) / 32768.)
        .collect();
    check.push_interleaved(&data).unwrap();
    let roundtrip = check.finish();
    assert!((roundtrip.integrated_lufs.unwrap() + 23.).abs() < 0.01);
    assert!(
        (roundtrip.true_peak_dbtp.unwrap()
            - normalized["encoded"]["true_peak_dbtp"].as_f64().unwrap())
        .abs()
            < 1e-10
    );
    let limited = query(
        &[
            &CMD[..4],
            &[
                "limited.wav",
                "--range",
                "2",
                "48002",
                "--ceiling",
                "-18",
                "--normalize",
                "-3",
            ],
        ]
        .concat(),
    );
    assert_eq!(
        limited["normalization"]["float_verification"]["outcome"],
        "peak_limited"
    );
    assert_eq!(limited["normalization"]["encoded_target_met"], false);
    assert!(
        limited["normalization"]["encoded"]["true_peak_dbtp"]
            .as_f64()
            .unwrap()
            <= -18.
    );
    for invalid in [
        &["--normalize", "-16"][..],
        &["--ceiling", "-1"],
        &["--normalize", "NaN", "--ceiling", "-1"],
        &["--normalize", "-18", "--ceiling", "1"],
        &[
            "--normalize",
            "-23",
            "--ceiling",
            "-1",
            "--range",
            "2",
            "19",
        ],
        &[
            "--normalize",
            "-23",
            "--ceiling",
            "-1",
            "--range",
            "90000",
            "140000",
        ],
    ] {
        run(dir, &[CMD, invalid].concat(), false);
        assert!(!dir.join("result.wav").exists());
    }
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

#[test]
fn export_depth_timestamp_dither_and_refusal_of_overload() {
    let tmp = fixture();
    let dir = tmp.path();
    let flags = ["--bwf", "--range", "8190", "8193", "--format", "s24"];
    let result = run(dir, &[CMD, &flags].concat(), true);
    assert!(result.contains("I24 BWF"));
    let wav = fs::read(dir.join("result.wav")).unwrap();
    let off = wav.windows(4).position(|w| w == b"bext").unwrap() + 8 + 338;
    assert_eq!(&wav[off..off + 8], &8190u64.to_le_bytes());
    let mut pcm = hound::WavReader::new(&wav[..]).unwrap();
    assert_eq!(pcm.spec().bits_per_sample, 24);
    assert_eq!(pcm.duration(), 3);
    assert_eq!(
        pcm.samples::<i32>().collect::<Result<Vec<_>, _>>().unwrap(),
        [262144, -2097152, 262144, -2097152, 262144, -2097152]
    );

    let export = |name, seed| {
        let options = [name, "--tpdf-seed", seed, "--format", "s16"];
        let args = [&CMD[..4], &options].concat();
        run(dir, &args, true);
        fs::read(dir.join(name)).unwrap()
    };
    let a = export("a.wav", "18");
    assert_eq!(a, export("b.wav", "18"));
    assert_ne!(a, export("c.wav", "19"));
    let mut pcm = hound::WavReader::new(&a[..]).unwrap();
    assert_eq!(pcm.spec().bits_per_sample, 16);
    for (i, s) in pcm.samples::<i16>().enumerate() {
        let target = if i < 4 {
            0
        } else if i % 2 == 0 {
            1024
        } else {
            -8192
        };
        assert!(s.unwrap().abs_diff(target) <= 1);
    }
    let base = [&CMD[..4], &["bad.wav"]].concat();
    for invalid in [
        &["--format", "mp3"][..],
        &["--tpdf-seed", "0"],
        &["--format", "f32", "--format", "s24"],
        &["--bwf", "--bwf"],
        &["--format", "s16", "--tpdf-seed", "-1"],
    ] {
        run(dir, &[&base[..], invalid].concat(), false);
        assert!(!dir.join("bad.wav").exists());
    }
    let file = dir.join("Studio.ardour");
    let xml = fs::read_to_string(&file)
        .unwrap()
        .replace("scale-amplitude=\"-0.5\"", "scale-amplitude=\"-3.0\"");
    fs::write(file, xml).unwrap();
    run(dir, &[&base[..], &["--format", "s16"]].concat(), false);
    assert!(!dir.join("bad.wav").exists());
    run(dir, &base, true);
    let mut pcm = hound::WavReader::open(dir.join("bad.wav")).unwrap();
    assert_eq!(pcm.samples::<f32>().nth(5).unwrap().unwrap(), -1.5);
}

#[test]
fn profile_tracks_exact_positions_even_in_an_incomplete_last_interval() {
    let tmp = fixture();
    let dir = tmp.path();
    let query = [
        "--analyze-playlist",
        "Studio.ardour",
        "r",
        "--range",
        "1",
        "18002",
    ];
    let result = run(dir, &query, true);
    let args = [&query[..], &["--profile", "peaks.jsonl"]].concat();
    let obj: serde_json::Value = serde_json::from_str(&run(dir, &args, true)).unwrap();
    let reference: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(obj["levels"], reference["levels"]);
    let summary = &obj["profile"];
    assert_eq!(summary["points"], 4);
    assert_eq!(summary["peak_frame"], 2);
    assert_eq!(summary["peak_channel"], 1);
    assert_eq!(summary["full_scale_samples"], 0);
    let raw = fs::read_to_string(dir.join("peaks.jsonl")).unwrap();
    let rows = raw
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["start"], 1);
    assert_eq!(rows[1]["peak_frame"], 4801);
    assert_eq!(rows[2]["sample_peak_dbfs"], serde_json::Value::Null);
    assert_eq!(rows[3]["start"], 14401);
    assert_eq!(rows[3]["end"], 18002);
    assert_eq!(rows[3]["partial"], true);
    assert!(rows[3]["momentary_lufs"].is_null());
    run(dir, &args, false);
    assert_eq!(raw, fs::read_to_string(dir.join("peaks.jsonl")).unwrap());
    for name in ["file.wav", "a.txt", "Studio.ardour"] {
        run(dir, &[&query[..], &["--profile", name]].concat(), false);
    }
    run(
        dir,
        &[&query[..], &["--profile", "bad.jsonl", "--layout", "LFE"]].concat(),
        false,
    );
    assert!(!dir.join("bad.jsonl").exists());
}

#[test]
#[cfg(unix)]
#[ignore = "Requires ffmpeg with FLAC support"]
fn lossless_disk_playlist_same_output_for_flac_and_pcm() {
    let tmp = fixture();
    let dir = tmp.path();
    let file = dir.join("Studio.ardour");
    let original = fs::read_to_string(&file).unwrap();
    let pool = dir.join("interchange/Studio/audiofiles");
    run(dir, CMD, true);
    let reference = fs::read(dir.join("result.wav")).unwrap();
    let input = pool.join("recording.wav");
    let flac = pool.join("recording.flac");
    assert!(
        Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-i"])
            .arg(&input)
            .args(["-c:a", "flac", "-frame_size", "192"])
            .arg(&flac)
            .status()
            .unwrap()
            .success()
    );
    fs::write(&file, original.replace("recording.wav", "recording.flac")).unwrap();
    run(dir, &[&CMD[..4], &["flac.wav"]].concat(), true);
    assert_eq!(reference, fs::read(dir.join("flac.wav")).unwrap());
    let mut bytes = fs::read(&flac).unwrap();
    bytes.truncate(bytes.len() - 100);
    fs::write(&flac, bytes).unwrap();
    run(dir, &[&CMD[..4], &["broken.wav"]].concat(), false);
    assert!(!dir.join("broken.wav").exists());
}

#[test]
fn explicit_container_includes_the_last_frame_and_never_renames_a_wave() {
    use daw_lab_audio::wave::WaveLayout;
    let tmp = fixture();
    let dir = tmp.path();
    for (container, depth, file) in [
        ("wav", "f32", "plain.wav"),
        ("aiff", "f32", "floating.aifc"),
        ("aiff", "s24", "integer.aiff"),
        ("aiff", "s16", "integer.aif"),
        ("w64", "s24", "wide.w64"),
        ("caf", "f32", "plain.caf"),
        ("caf", "s16", "integer.caf"),
    ] {
        let options = [
            file,
            "--container",
            container,
            "--range",
            "2",
            "8194",
            "--format",
            depth,
        ];
        let args = [&CMD[..4], &options].concat();
        run(dir, &args, true);
        let mut f = fs::File::open(dir.join(file)).unwrap();
        let wave = WaveLayout::inspect(&mut f).unwrap();
        assert_eq!(
            (wave.frames(), wave.channels(), wave.rate()),
            (8192, 2, 48000)
        );
        let mut actual = [0.; 2];
        wave.read_interleaved(&mut f, 8191, &mut actual, &mut [0u8; 32])
            .unwrap();
        assert_eq!(actual, [0.03125, -0.25]);
        run(dir, &args, false);
    }
    for options in [
        &["bad.wav", "--container", "caf"][..],
        &["bad.aiff", "--container", "aiff"],
        &["bad.caf", "--container", "caf", "--bwf"],
        &["bad.w64", "--container", "w64", "--bwf"],
        &["bad.aifc", "--container", "aiff", "--format", "s16"],
        &["bad.wav", "--container", "unknown"],
    ] {
        run(dir, &[&CMD[..4], options].concat(), false);
        assert!(!dir.join(options[0]).exists());
    }
}

#[test]
fn edge_plans_use_absolute_half_open_ranges_without_trimming_the_profile() {
    use serde_json::{Value, json};
    let temp = fixture();
    let dir = temp.path();
    let file = dir.join("Studio.ardour");
    let before = fs::read(&file).unwrap();
    let query = |args: &[&str]| -> Value {
        let report = run(
            dir,
            &[&["--analyze-playlist", "Studio.ardour", "r"][..], args].concat(),
            true,
        );
        serde_json::from_str(&report).unwrap()
    };
    let strict = query(&[
        "--edges",
        "strict",
        "--range",
        "1",
        "8500",
        "--threshold-dbfs",
        "-320",
    ]);
    assert_eq!(strict["edges"]["signal_range"], json!([2, 8194]));
    assert_eq!(strict["edges"]["keep_range"], json!([2, 8194]));
    assert_eq!(strict["edges"]["report"]["leading_silence"], 1);
    assert_eq!(strict["edges"]["report"]["trailing_silence"], 306);
    let voice = query(&[
        "--range",
        "1",
        "8500",
        "--profile",
        "line.jsonl",
        "--edges",
        "voice",
    ]);
    assert_eq!(voice["levels"], strict["levels"]);
    assert_eq!(voice["edges"]["keep_range"], json!([1, 8500]));
    assert_eq!(voice["edges"]["report"]["signal_start"], 1);
    assert_eq!(voice["edges"]["report"]["plan"]["tail_missing"], 11694);
    assert_eq!(
        voice["edges"]["report"]["settings"]["threshold_dbfs"],
        -60.0
    );
    assert_eq!(voice["profile"]["points"], 2);
    let silent = query(&["--edges", "voice", "--range", "8194", "9000"]);
    assert_eq!(silent["edges"]["report"]["status"], "silence");
    assert!(silent["edges"]["keep_range"].is_null());
    let single = query(&["--edges", "voice", "--range", "2", "3"]);
    assert_eq!(single["edges"]["report"]["status"], "unconfirmed");
    assert!(single["edges"]["signal_range"].is_null());
    for bad in [
        &["--edges", "trim"][..],
        &["--edges", "strict", "--edges", "voice"],
        &["--threshold-dbfs", "-60"],
        &["--edges", "voice", "--threshold-dbfs", "0"],
        &["--edges", "voice", "--threshold-dbfs", "NaN"],
    ] {
        run(
            dir,
            &[
                &[
                    "--analyze-playlist",
                    "Studio.ardour",
                    "r",
                    "--profile",
                    "bad.jsonl",
                ],
                bad,
            ]
            .concat(),
            false,
        );
        assert!(!dir.join("bad.jsonl").exists());
    }
    assert_eq!(fs::read(file).unwrap(), before);
}

fn saved_strip(tmp: &TempDir) -> String {
    let path = tmp.path().join("Studio.ardour");
    let mut xml = fs::read_to_string(&path).unwrap();
    let a = xml.find("<Route ").unwrap();
    let b = xml.find("</Route>").unwrap();
    xml.replace_range(a..b,r#"<Route id="119" name="Voice" version="7003" default-type="audio"
        mode="Normal" active="1" disk-io-point="DiskIOPreFader" audio-playlist="182">
    <PresentationInfo flags="AudioTrack" order="1"/>
    <Controllable name="solo" value="0" self-solo="0" soloed-by-upstream="0" soloed-by-downstream="0"/>
    <Controllable name="solo-safe" value="0" solo-safe="0"/>
    <Controllable name="solo-iso" value="0" solo-isolated="0"/>
    <IO direction="Input" name="Voice" default-type="audio">
        <Port name="in1" direction="Input" type="audio"/><Port name="in2" direction="Input" type="audio"/>
    </IO>
    <IO direction="Output" name="Voice" default-type="audio">
        <Port name="out1" direction="Output" type="audio"/><Port name="out2" direction="Output" type="audio"/>
    </IO>
    <MuteMaster mute-point="Main" muted="0"/>
    <Controllable name="mute" value="0"/>
    <Controllable name="phase" value="1" phase-invert="01"/>
    <Controllable name="monitor" value="0" monitoring=""/>
    <Controllable name="rec-enable" value="0"/>
    <Pannable>
        <Controllable name="pan-azimuth" value="0.5"/>
        <Controllable name="pan-width" value="0"/>
    </Pannable>
    <Processor type="diskwriter" active="1"/>
    <Processor type="diskreader" active="1"/>
    <Processor type="polarity" active="1"/>
    <Processor type="trim" active="1"><Controllable name="trimcontrol" value="0.5"/></Processor>
    <Processor type="amp" active="1"><Controllable name="gaincontrol" value="0.25"/>
        <Automation><AutomationList automation-id="gain" interpolation-style="Linear"
            time-domain="AudioTime" state="Play"><events>a0 1</events></AutomationList></Automation>
    </Processor>
    <Processor type="main-outs" active="1" role="Main" own-input="1" own-output="0" output="Voice">
        <PannerShell bypassed="0" user-panner="" linked-to-route="1"/>
    </Processor>
    <Slavable/>"#);
    xml = xml.replace(
        r#"<Playlist id="pl">"#,
        r#"<Playlist id="182" type="audio">"#,
    );
    fs::write(path, &xml).unwrap();
    xml
}

#[test]
fn analyze_and_render_use_the_same_isolated_strip_without_loading_user_plugins() {
    let tmp = fixture();
    let xml = saved_strip(&tmp);
    let dir = tmp.path();
    let file = dir.join("Studio.ardour");
    let render = [
        "--render-strip",
        "Studio.ardour",
        "119",
        "--out",
        "post.wav",
    ];
    run(dir, &render, true);
    let mut wav = hound::WavReader::open(dir.join("post.wav")).unwrap();
    let pcm = wav.samples::<f32>().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(pcm.len(), (8192 + 2) * 2);
    assert_eq!(&pcm[..4], &[0.; 4]);
    // Source gain, negative region scale, trim, left polarity, Play
    // overriding the saved fader, and a centered balance panner.
    assert!(
        pcm[4..]
            .as_chunks::<2>()
            .0
            .iter()
            .all(|&p| p == [-0.015625, -0.125])
    );
    let analyze = [
        "--analyze-strip",
        "Studio.ardour",
        "119",
        "--profile",
        "post.jsonl",
        "--edges",
        "strict",
        "--local-spline",
    ];
    let result: serde_json::Value = serde_json::from_str(&run(dir, &analyze, true)).unwrap();
    assert_eq!(result["point"], "strip");
    assert_eq!(result["local_spline"], true);
    let db = result["profile"]["sample_peak_dbfs"].as_f64().unwrap();
    assert!((db - 20. * 0.125_f64.log10()).abs() < 1e-4);
    assert_eq!(result["profile"]["peak_frame"], 2);
    run(dir, &render, false);
    run(dir, &analyze, false);
    assert_eq!(fs::read_to_string(&file).unwrap(), xml);
    let bad = xml.replace("<Slavable/>", r#"<Processor type="lv2" active="1"/>"#);
    fs::write(&file, bad).unwrap();
    for op in ["--render-strip", "--analyze-strip"] {
        let (flag, output) = if op == "--render-strip" {
            ("--out", "bad.wav")
        } else {
            ("--profile", "bad.jsonl")
        };
        run(dir, &[op, "Studio.ardour", "119", flag, output], false);
        assert!(!dir.join(output).exists());
    }
    run(
        dir,
        &[
            "--render-playlist",
            "Studio.ardour",
            "119",
            "--out",
            "dry.wav",
        ],
        true,
    );
    run(
        dir,
        &[
            "--analyze-playlist",
            "Studio.ardour",
            "119",
            "--local-spline",
        ],
        false,
    );
    run(
        dir,
        &[
            "--render-strip",
            "Studio.ardour",
            "119",
            "--out",
            "bad.wav",
            "--local-spline",
            "--local-spline",
        ],
        false,
    );
}

// Turn the same saved stereo strip into a branched mix. Both channels feed
// the mono bus. Its output feeds both Master inputs, with Voice L also dry.
fn saved_mix(tmp: &TempDir) -> String {
    let mut xml = saved_strip(tmp);
    let inputs = xml.find("<IO ").unwrap();
    let mute = xml.find("<MuteMaster ").unwrap();
    xml.replace_range(
        inputs..mute,
        r#"<IO id="120" direction="Input" name="Voice" default-type="audio">
        <Port name="Voice/audio_in 1" direction="Input" type="audio"/>
        <Port name="Voice/audio_in 2" direction="Input" type="audio"/>
    </IO>
    <IO id="121" direction="Output" name="Voice" default-type="audio">
        <Port name="Voice/audio_out 1" direction="Output" type="audio">
            <Connection other="Sum/audio_in 1"/><Connection other="Master/audio_in 1"/>
        </Port>
        <Port name="Voice/audio_out 2" direction="Output" type="audio">
            <Connection other="Sum/audio_in 1"/>
        </Port>
    </IO>"#,
    );
    let controls = |name: &str, phase: &str| {
        format!(
            r#"
    <Controllable name="solo" value="0" self-solo="0" soloed-by-upstream="0" soloed-by-downstream="0"/>
    <Controllable name="solo-safe" value="0" solo-safe="0"/>
    <Controllable name="solo-iso" value="0" solo-isolated="0"/>
    <MuteMaster mute-point="Main" muted="0"/>
    <Controllable name="mute" value="0"/>
    <Controllable name="phase" value="1" phase-invert="{phase}"/>
    <Pannable>
        <Controllable name="pan-azimuth" value="0.5"/>
        <Controllable name="pan-width" value="0"/>
    </Pannable>
    <Processor type="polarity" active="1"/>
    <Processor type="trim" active="1"><Controllable name="trimcontrol" value="1"/></Processor>
    <Processor type="amp" active="1"><Controllable name="gaincontrol" value="0.5"/></Processor>
    <Processor type="main-outs" active="1" role="Main" own-input="1" own-output="0" output="{name}">
        <PannerShell bypassed="0" user-panner="" linked-to-route="1"/>
    </Processor>"#
        )
    };
    let sum = controls("Sum", "1");
    let master = controls("Master", "01");
    let buses = format!(
        r#"
<Route id="41" name="Sum" version="7003" default-type="audio" strict-io="0"
       active="1" meter-point="MeterPostFader" disk-io-point="DiskIOPreFader">
    <PresentationInfo flags="AudioBus" order="2"/>
    <IO id="42" direction="Input" name="Sum" default-type="audio">
        <Port name="Sum/audio_in 1" direction="Input" type="audio">
            <Connection other="Voice/audio_out 1"/><Connection other="Voice/audio_out 2"/>
        </Port>
    </IO>
    <IO id="43" direction="Output" name="Sum" default-type="audio">
        <Port name="Sum/audio_out 1" direction="Output" type="audio">
            <Connection other="Master/audio_in 1"/><Connection other="Master/audio_in 2"/>
        </Port>
    </IO>
    <Processor type="intreturn" active="1"/>
    {sum}
</Route>
<Route id="26" name="Master" version="7003" default-type="audio" strict-io="1"
       active="1" meter-point="MeterOutput" disk-io-point="DiskIOPreFader" volume-applies-to-output="1">
    <PresentationInfo flags="MasterOut"/>
    <IO id="27" direction="Input" name="Master" default-type="audio">
        <Port name="Master/audio_in 1" direction="Input" type="audio">
            <Connection other="Sum/audio_out 1"/><Connection other="Voice/audio_out 1"/>
        </Port>
        <Port name="Master/audio_in 2" direction="Input" type="audio">
            <Connection other="Sum/audio_out 1"/>
        </Port>
    </IO>
    <IO id="28" direction="Output" name="Master" default-type="audio">
        <Port name="Master/audio_out 1" direction="Output" type="audio"/>
        <Port name="Master/audio_out 2" direction="Output" type="audio"/>
    </IO>
    <Controllable name="mastervolume" value="1"/>
    {master}
</Route>"#
    );
    xml.insert_str(xml.find("</Routes>").unwrap(), &buses);
    fs::write(tmp.path().join("Studio.ardour"), &xml).unwrap();
    xml
}

#[test]
fn render_and_analyze_mix_at_mono_bus_and_stereo_master() {
    // The clip starts at 2 from source frame 1. Its pulse at 4097 is
    // exactly the second processing cycle's first frame for the seek.
    let tmp = fixture_with_pulse(Some(4096));
    let xml = saved_mix(&tmp);
    let dir = tmp.path();
    let input = dir.join("interchange/Studio/audiofiles/recording.wav");
    let original = fs::read(&input).unwrap();
    // Voice = [-1/64, -1/8]. Sum = -(L+R)/2. Master = [-(Sum+L), Sum]/2.
    for (id, expected, peak_channel, range, start, end) in [
        ("41", &[9_f32 / 128.][..], 0, &[][..], 0, 8194),
        (
            "26",
            &[-7. / 256., 9. / 256.],
            1,
            &["--range", "1", "8196"],
            1,
            8196,
        ),
    ] {
        let wav = format!("{id}.wav");
        let profile = format!("{id}.jsonl");
        let render = [
            &["--render-mix", "Studio.ardour", id, "--out", &wav][..],
            range,
        ]
        .concat();
        run(dir, &render, true);
        let mut reader = hound::WavReader::open(dir.join(wav)).unwrap();
        assert_eq!(reader.spec().sample_rate, 48000);
        assert_eq!(usize::from(reader.spec().channels), expected.len());
        let mut samples = reader.samples::<f32>();
        for frame in start..end {
            for &level in expected {
                let value = match frame {
                    4097 => 2. * level,
                    2..8194 => level,
                    _ => 0.,
                };
                assert_eq!(
                    samples.next().unwrap().unwrap().to_bits(),
                    value.to_bits(),
                    "bus {id}, frame {frame}"
                );
            }
        }
        assert!(samples.next().is_none());
        let analyze = [
            &[
                "--analyze-mix",
                "Studio.ardour",
                id,
                "--profile",
                &profile,
                "--edges",
                "strict",
            ][..],
            range,
        ]
        .concat();
        let report: serde_json::Value = serde_json::from_str(&run(dir, &analyze, true)).unwrap();
        assert_eq!(report["point"], "mix");
        assert_eq!(report["bus"], id);
        assert!(report.get("track").is_none());
        assert_eq!(report["start"], start);
        assert_eq!(report["end"], end);
        assert_eq!(
            report["edges"]["signal_range"],
            serde_json::json!([2, 8194])
        );
        assert_eq!(report["profile"]["peak_frame"], 4097);
        assert_eq!(report["profile"]["peak_channel"], peak_channel);
        let db = report["profile"]["sample_peak_dbfs"].as_f64().unwrap();
        let peak = 2. * f64::from(expected[peak_channel]);
        assert!((db - 20. * peak.log10()).abs() < 1e-4);
        let rows: Vec<serde_json::Value> = fs::read_to_string(dir.join(profile))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["start"], start);
        assert_eq!(rows[0]["peak_frame"], 4097);
        assert_eq!(rows[0]["peak_channel"], peak_channel);
        assert_eq!(rows[1]["end"], end);
        assert_eq!(rows[1]["partial"], true);
    }
    assert_eq!(fs::read(input).unwrap(), original);
    assert_eq!(fs::read_to_string(dir.join("Studio.ardour")).unwrap(), xml);
}

#[test]
fn mix_never_publishes_a_partial_graph_or_ignores_an_upstream_plugin() {
    let tmp = fixture();
    let xml = saved_mix(&tmp);
    let dir = tmp.path();
    let file = dir.join("Studio.ardour");
    let input = dir.join("interchange/Studio/audiofiles/recording.wav");
    let original = fs::read(&input).unwrap();
    for (from, to) in [
        (r#"<Connection other="Voice/audio_out 2"/>"#, ""),
        (
            r#"<Processor type="intreturn" active="1"/>"#,
            r#"<Processor type="intreturn" active="1"/><Processor type="lv2" active="1"/>"#,
        ),
        (
            r#"name="mastervolume" value="1""#,
            r#"name="mastervolume" value="0.6875""#,
        ),
    ] {
        let broken = xml.replacen(from, to, 1);
        assert_ne!(broken, xml);
        fs::write(&file, &broken).unwrap();
        for (command, flag, output) in [
            ("--render-mix", "--out", "bad.wav"),
            ("--analyze-mix", "--profile", "bad.jsonl"),
        ] {
            let result = invoke(dir, &[command, "Studio.ardour", "26", flag, output]);
            assert_eq!(
                result.status.code(),
                Some(1),
                "{command} {from}: {result:?}"
            );
            assert!(result.stdout.is_empty());
            assert!(!result.stderr.is_empty());
            assert!(!dir.join(output).exists());
            assert_eq!(fs::read(&input).unwrap(), original);
            assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
            assert_eq!(fs::read_to_string(&file).unwrap(), broken);
        }
    }
}
