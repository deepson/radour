use daw_lab_audio::media;
use daw_lab_core::{Edit, Param, Project, pcm_id};
use std::process::Command;

#[test]
fn cli_roundtrip_import_srt_apply_restore_and_refuse_overwrite() {
    let dir = std::env::temp_dir().join(format!(
        "daw-lab-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_daw-lab"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(run(&["--render", "demo.wav"]));
    let srt = "1\n00:00:00,440 --> 00:00:02,700\nДоброе утро.\n\n2\n00:00:03,100 --> 00:00:04,610\nДоброе.";
    std::fs::write(dir.join("test.srt"), srt).unwrap();
    assert!(run(&[
        "--wav",
        "demo.wav",
        "--srt",
        "test.srt",
        "--render",
        "import.wav"
    ]));
    let (rate, pcm) = media::read(&dir.join("demo.wav")).unwrap();
    let frames = pcm.len() as u64;
    let mut p = Project {
        version: 1,
        rate,
        frames,
        pcm: pcm_id(&pcm),
        cues: daw_lab_core::subtitles::parse(srt, rate, frames).unwrap(),
        edit: Edit::default(),
    };
    p.edit.adjust(&p.cues[0], Param::Gain, 3);
    media::save(&dir.join("session.json"), &p).unwrap();
    let cmd = |out: &str| {
        run(&[
            "--wav",
            "demo.wav",
            "--state",
            "session.json",
            "--render",
            out,
        ])
    };
    assert!(cmd("a.wav"));
    assert!(!cmd("a.wav"));
    assert!(cmd("b.wav"));
    assert_eq!(
        std::fs::read(dir.join("a.wav")).unwrap(),
        std::fs::read(dir.join("b.wav")).unwrap()
    );
    assert!(!run(&["--state", "session.json", "--render", "wrong.wav"]));
    let (_, y) = media::read(&dir.join("a.wav")).unwrap();
    let (_, x) = media::read(&dir.join("import.wav")).unwrap();
    assert_eq!(x.len(), y.len());
    assert_eq!(x[130000..], y[130000..]);
    let power = |s: &[f32]| {
        s[24000..124000]
            .iter()
            .map(|n| (*n as f64).powi(2))
            .sum::<f64>()
    };
    assert!((10. * (power(&y) / power(&x)).log10() - 3.).abs() < 0.001);
    std::fs::remove_dir_all(&dir).unwrap()
}
