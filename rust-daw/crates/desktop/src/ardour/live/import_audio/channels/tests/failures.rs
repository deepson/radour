// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::ardour::live::import_audio::{stage, with_stage};

/// Inject a short write followed by ENOSPC, without filling a filesystem.
struct Limited {
    file: fs::File,
    remaining: usize,
}

impl io::Write for Limited {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let n = self.file.write(&buf[..buf.len().min(self.remaining)])?;
        self.remaining -= n;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[test]
fn disk_full_in_last_of_sixteen_channels_cleans_partial_files_and_allows_retry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("input.wav");
    fixture(&path, 16, 48000, None);
    let original = fs::read(&path).unwrap();
    let err = with_stage(root.path(), |dir| {
        let input = Input::inspect(&path, fs::File::open(&path)?)?;
        let spec = Spec {
            channels: 1,
            frames: input.frames,
            rate: input.rate,
            encoding: Encoding::F32,
            time_reference: None,
            tpdf_seed: None,
        };
        let names = (1..=16).map(|i| format!("channel-{i}.wav")).collect();
        let mut plan = Plan {
            input,
            channel: None,
            spec,
            names,
        };
        let mut files = vec![];
        for name in &plan.names {
            files.push(Limited {
                file: fs::File::create_new(dir.join(name))?,
                remaining: usize::MAX,
            });
        }
        files[15].remaining = 9001;
        let result = plan.stream(Quality::Standard, &mut files);
        assert!(files[0].file.metadata()?.len() > 9001);
        assert_eq!(files[15].file.metadata()?.len(), 9001);
        result?;
        panic!("ENOSPC ignored")
    })
    .unwrap_err();
    assert_eq!(
        err.downcast_ref::<io::Error>().unwrap().kind(),
        io::ErrorKind::StorageFull
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    let status = with_stage(root.path(), |dir| {
        let names = stage(dir, std::slice::from_ref(&path))?;
        let (names, _) = prepare(dir, &names, 48000, None, Channels::Split)?;
        assert_eq!(names.len(), 16);
        Ok("ok".into())
    })
    .unwrap();
    assert_eq!(status, "ok");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    assert_eq!(fs::read(path).unwrap(), original);
}

#[cfg(target_os = "linux")]
#[test]
fn exhausted_descriptors_leave_no_private_import_directory() {
    // Limit only the dedicated child. Never change limits in the cargo test
    // process or rely on the amount of descriptor headroom on the host.
    const CHILD: &str = "RADOUR_MEDIA_NOFILE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        if !Path::new("/usr/bin/prlimit").is_file() {
            eprintln!("Skipping the descriptor-limit subprocess without util-linux prlimit");
            return;
        }
        let output = std::process::Command::new("/usr/bin/prlimit")
            .args(["--nofile=64:64", "--"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--test-threads=1",
                "--nocapture",
                "exhausted_descriptors_leave_no_private_import_directory",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("EMFILE cleanup verified"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("input.wav");
    fixture(&path, 16, 48000, None);
    let mut held = Vec::new();
    for _ in 0..64 {
        match fs::File::open(&path) {
            Ok(f) => held.push(f),
            Err(_) => break,
        }
    }
    assert!(held.len() >= 10 && held.len() < 64);
    held.truncate(held.len() - 10);
    for keep_open in [false, true] {
        let err = with_stage(root.path(), |dir| {
            let names = stage(dir, std::slice::from_ref(&path))?;
            if keep_open {
                for _ in 0..64 {
                    held.push(fs::File::open(&path)?);
                }
            } else {
                prepare(dir, &names, 48000, None, Channels::Split)?;
            }
            panic!("expected EMFILE")
        })
        .unwrap_err();
        assert_eq!(
            err.downcast_ref::<io::Error>().unwrap().raw_os_error(),
            Some(rustix::io::Errno::MFILE.raw_os_error())
        );
    }
    drop(held);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    assert!(path.is_file());
    println!("EMFILE cleanup verified");
}

#[cfg(unix)]
#[test]
fn damaged_flac_payload_cannot_publish_partial_channels() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let raw: Vec<u8> = (0..49152i32)
        .flat_map(|i| ((i * 19391) as i16).to_le_bytes())
        .collect();
    fs::write(dir.join("input.raw"), raw).unwrap();
    assert!(
        std::process::Command::new("flac")
            .current_dir(dir)
            .args([
                "--silent",
                "--no-padding",
                "--no-seektable",
                "--force-raw-format",
                "--endian=little",
                "--sign=signed",
                "--channels=3",
                "--sample-rate=48000",
                "--blocksize=1024",
                "--bps=16",
                "-o",
                "poly.flac",
                "input.raw"
            ])
            .status()
            .unwrap()
            .success()
    );
    let path = dir.join("poly.flac");
    let mut data = fs::read(&path).unwrap();
    let n = data.len();
    data[n * 3 / 8..n * 5 / 8].fill(0);
    fs::write(&path, &data).unwrap();
    for mode in [Channels::Split, Channels::Mono(2)] {
        let result = with_stage(dir, |stage_dir| {
            let names = stage(stage_dir, std::slice::from_ref(&path))?;
            prepare(stage_dir, &names, 48000, None, mode)?;
            Ok("unexpected success".into())
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
        assert_eq!(fs::read(&path).unwrap(), data);
    }
}
