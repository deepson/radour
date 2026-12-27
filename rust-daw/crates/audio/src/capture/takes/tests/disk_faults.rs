// SPDX-License-Identifier: GPL-3.0-or-later
//! Small disposable regular files only. Inject damage into our own stage,
//! after the worker acknowledged its bytes but before sealing the BWF.
use super::*;
use std::os::unix::fs::FileExt;

const BUS: Config = Config {
    channels: 6,
    rate: 8000,
    start: 34567,
    end: None,
    max_block: 2000,
    queue_frames: 4096,
};
const WINDOW: Punch = Punch {
    start: BUS.start,
    end: None,
    repeat_every: None,
};

// A concurrently spawned child can hold the open file description
// between fork and exec. Keep a duplicate alive without timing a fork.
fn inherited_stage_descriptor(conflict: bool) {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("take.wav");
    let (recorder, mut input) = start_punched(&dest, BUS, WINDOW).unwrap();
    let stage = recorder.stage.as_ref().unwrap();
    let inherited = stage.as_file().try_clone().unwrap();
    let partial = stage.path().to_owned();
    input.push_interleaved(BUS.start, &[0.5; 24]).unwrap();
    wait_for(&recorder, 4);
    assert_eq!(
        Recovery::open_pending(&partial).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    if conflict {
        fs::write(&dest, b"existing").unwrap();
        let failure = recorder.finish().unwrap_err();
        assert_eq!(failure.error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        assert_eq!(Recovery::open_pending(partial).unwrap().frames(), 4);
    } else {
        recorder.finish().unwrap();
        File::open(&dest).unwrap().try_lock_shared().unwrap();
    }
    drop(inherited);
}

#[test]
fn inherited_descriptor_does_not_block_salvage() {
    inherited_stage_descriptor(true);
}

#[test]
fn inherited_descriptor_does_not_block_published_readers() {
    inherited_stage_descriptor(false);
}

fn wait_for(recorder: &Recorder, frames: u64) {
    let limit = std::time::Instant::now() + Duration::from_secs(5);
    while recorder.progress().written != frames {
        assert!(std::time::Instant::now() < limit);
        thread::sleep(Duration::from_millis(1));
    }
}

fn damage_after_acknowledgement(window: Option<Punch>) {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("not-published.wav");
    let (recorder, mut input) = start_with(&dest, BUS, window, |file| file).unwrap();
    let first = vec![0.125; 2000 * 6];
    input.push_interleaved(BUS.start, &first).unwrap();
    wait_for(&recorder, 2000);
    input
        .push_interleaved(BUS.start + 2000, &vec![0.75; 2000 * 6])
        .unwrap();
    wait_for(&recorder, 4000);

    // Keep length, all six channel slots and sample validity unchanged.
    // Replace one sample in the last channel by a stale one-period value.
    let stage = recorder.stage.as_ref().unwrap();
    let size = stage.as_file().metadata().unwrap().len();
    stage
        .as_file()
        .write_all_at(&0.125f32.to_le_bytes(), size - 4)
        .unwrap();
    let failure = recorder.finish().unwrap_err();
    assert_eq!(failure.error.kind(), ErrorKind::InvalidData);
    assert!(failure.progress.io_failed);
    assert_eq!(failure.progress.written, 4000);
    assert!(!dest.exists());
    let prefix = failure.partial.unwrap();
    let repaired = dir.path().join("verified.wav");
    assert!(prefix.save_as(&repaired).is_err());
    assert!(!repaired.exists());
    if window.is_some() {
        let older = Recovery::open_pending(prefix.path()).unwrap();
        assert_eq!(older.frames(), 2000);
        older.save_as(&repaired).unwrap();
        assert_eq!(samples(&repaired), first);
    }
}

#[test]
fn ordinary_take_never_publishes_changed_pcm_with_the_right_length() {
    damage_after_acknowledgement(None);
}

#[test]
fn journaled_take_keeps_the_older_intact_checkpoint_if_the_last_channel_is_stale() {
    damage_after_acknowledgement(Some(WINDOW));
}

// Write the first N bytes to a small real file. Route the next write to
// a read-only descriptor for the very same file. The kernel rejects it.
// No changes to mounts, quotas, resource limits or device files.
struct RefusedWrite {
    writer: File,
    read_only: File,
    remaining: usize,
}

impl Write for RefusedWrite {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return self.read_only.write(bytes);
        }
        let count = self
            .writer
            .write(&bytes[..bytes.len().min(self.remaining)])?;
        self.remaining -= count;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

#[test]
fn interrupted_first_disk_chunk_has_a_restart_checkpoint_for_whole_frames_only() {
    for tail in [0, 1, 4, 20, 23] {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("refused.wav");
        let (recorder, mut input) = start_with(&dest, BUS, Some(WINDOW), |writer| {
            let path = dir
                .path()
                .read_dir()
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            RefusedWrite {
                writer,
                read_only: File::open(path).unwrap(),
                remaining: 3 * 24 + tail,
            }
        })
        .unwrap();
        let block: Vec<f32> = (0..24).map(|i| i as f32).collect();
        input.push_interleaved(BUS.start, &block).unwrap();
        let failure = recorder.finish().unwrap_err();
        assert!(failure.error.raw_os_error().is_some());
        assert_eq!(failure.progress.written, 3);
        assert!(failure.progress.io_failed && !dest.exists());
        let pending = failure.partial.unwrap().path().to_owned();
        let before = fs::read(&pending).unwrap();
        let receipt = Recovery::open_pending(&pending).unwrap();
        assert_eq!(receipt.frames(), 3);
        let saved = dir.path().join("prefix.wav");
        receipt.save_as(&saved).unwrap();
        assert_eq!(samples(&saved), block[..18]);
        assert_eq!(fs::read(&pending).unwrap(), before);
        assert_eq!(
            before.len(),
            bwf::header_size(Plan::new(BUS, Some(WINDOW)).unwrap()) + 3 * 24 + tail
        );
    }
}

// The first 100 frames already have a receipt. The failed flush must
// preserve the following 100 acknowledged frames when a final receipt
// still fits in the initially allocated header.
#[test]
fn failed_flush_preserves_unscheduled_frames_for_restart_and_still_refuses_success() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("not-flushed.wav");
    let (recorder, mut input) = start_with(&dest, BUS, Some(WINDOW), FlushError).unwrap();
    input.push_interleaved(BUS.start, &[0.5; 600]).unwrap();
    wait_for(&recorder, 100);
    input
        .push_interleaved(BUS.start + 100, &[-0.5; 600])
        .unwrap();
    let failure = recorder.finish().unwrap_err();
    assert_eq!(failure.error.kind(), ErrorKind::StorageFull);
    assert!(failure.progress.io_failed && !dest.exists());
    let pending = failure.partial.unwrap().path().to_owned();
    let receipt = Recovery::open_pending(&pending).unwrap();
    assert_eq!(receipt.frames(), 200);
    let saved = dir.path().join("verified.wav");
    receipt.save_as(&saved).unwrap();
    assert_eq!(samples(&saved), [[0.5; 600], [-0.5; 600]].concat());
}

#[test]
fn process_exit_between_disk_error_and_finish_preserves_the_wrapped_prefix() {
    // Five queue frames. The second reservation straddles the wrap. Its
    // fourth frame is interrupted one byte before the sixth channel ends.
    const CHILD: &str = "RADOUR_TAKES_SHORT_WRITE_CHILD";
    let config = Config {
        queue_frames: 5,
        max_block: 4,
        ..BUS
    };
    let pcm: Vec<_> = (0..7 * 6).map(|i| (i as f32 - 20.) / 32.).collect();
    if let Some(marker) = std::env::var_os(CHILD) {
        let path = std::env::current_dir().unwrap();
        assert_eq!(path, PathBuf::from(marker));
        assert_eq!(fs::read(path.join("marker")).unwrap(), b"private");
        let (mut recorder, mut input) =
            start_with(&path.join("take.wav"), config, Some(WINDOW), |writer| {
                let partial = path
                    .read_dir()
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|f| f.extension().is_some_and(|ext| ext == "partial"))
                    .unwrap();
                RefusedWrite {
                    writer,
                    read_only: File::open(partial).unwrap(),
                    remaining: 7 * 24 - 1,
                }
            })
            .unwrap();
        assert_eq!(input.push_interleaved(BUS.start, &pcm[..18]), Ok(3));
        wait_for(&recorder, 3);
        let limit = std::time::Instant::now() + Duration::from_secs(5);
        while input.free_frames() != 5 {
            assert!(std::time::Instant::now() < limit);
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(input.push_interleaved(BUS.start + 3, &pcm[18..]), Ok(4));
        let outcome = recorder.worker.take().unwrap().join().unwrap();
        assert!(outcome.result.unwrap_err().raw_os_error().is_some());
        assert_eq!(recorder.progress().written, 6);
        assert!(recorder.progress().io_failed);
        assert_eq!(
            input.push_interleaved(BUS.start + 7, &[0.; 6]),
            Err(InputError::Stopped)
        );
        // No finish, Drop, manual sealing or in-memory recovery token.
        std::process::exit(0);
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("marker"), b"private").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            concat!(
                module_path!(),
                "::process_exit_between_disk_error_and_finish_preserves_the_wrapped_prefix"
            )
            .split_once("::")
            .unwrap()
            .1,
        ])
        .env(CHILD, &root)
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!root.join("take.wav").exists());
    let partial = root
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|f| f.extension().is_some_and(|ext| ext == "partial"))
        .unwrap();
    let before = fs::read(&partial).unwrap();
    let receipt = Recovery::open_pending(&partial).unwrap();
    assert_eq!(receipt.frames(), 6);
    let collision = root.join("occupied");
    fs::write(&collision, b"preserve").unwrap();
    assert_eq!(
        receipt.save_as(&collision).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&collision).unwrap(), b"preserve");
    let copy = root.join("new.wav");
    receipt.save_as(&copy).unwrap();
    assert_eq!(samples(&copy), pcm[..36]);
    assert_eq!(fs::read(&partial).unwrap(), before);
    assert_eq!(
        before.len(),
        bwf::header_size(Plan::new(config, Some(WINDOW)).unwrap()) + 7 * 24 - 1
    );

    // Loss of a confirmed byte invalidates the newest receipt but leaves
    // the previous three complete frames and their channel order intact.
    File::options()
        .write(true)
        .open(&partial)
        .unwrap()
        .set_len(before.len() as u64 - 24)
        .unwrap();
    let earlier = Recovery::open_pending(&partial).unwrap();
    assert_eq!(earlier.frames(), 3);
    let fallback = root.join("earlier.wav");
    earlier.save_as(&fallback).unwrap();
    assert_eq!(samples(&fallback), pcm[..18]);
    assert!(receipt.save_as(root.join("stale.wav")).is_err());
    assert!(!root.join("stale.wav").exists());
}

#[test]
fn a_truncated_last_channel_or_extra_byte_never_becomes_a_successful_take() {
    for size_change in [-23_i64, -4, -1, 1] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unpublished.wav");
        let (recorder, mut input) = start_punched(&path, BUS, WINDOW).unwrap();
        input.push_interleaved(BUS.start, &[0.25; 12]).unwrap();
        wait_for(&recorder, 2);
        let stage = recorder.stage.as_ref().unwrap();
        let size = stage.as_file().metadata().unwrap().len();
        stage
            .as_file()
            .set_len(size.checked_add_signed(size_change).unwrap())
            .unwrap();
        let failure = recorder.finish().unwrap_err();
        assert!(failure.progress.io_failed && !path.exists());
        let pending = failure.partial.unwrap();
        let receipt = Recovery::open_pending(pending.path());
        if size_change < 0 {
            assert!(receipt.is_err());
            assert!(pending.save_as(&path).is_err());
            assert!(!path.exists());
        } else {
            receipt.unwrap().save_as(&path).unwrap();
            assert_eq!(samples(&path), [0.25; 12]);
        }
    }
}

#[test]
fn failed_checkpoint_does_not_publish_or_create_a_false_restart_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unpublished.wav");
    let plan = Plan::new(BUS, Some(WINDOW)).unwrap();
    let stage = disk::stage(&path, plan).unwrap();
    let read_only = File::open(stage.path()).unwrap();
    let checkpoints = journal::Checkpoints::new(plan, &read_only).unwrap();
    let shared = Arc::new(Shared::default());
    let (mut input, queue) = Input::prepare(plan, shared.clone());
    input.push_interleaved(BUS.start, &[0.25; 12]).unwrap();
    shared.stop();
    let outcome = disk::record(
        stage.as_file().try_clone().unwrap(),
        queue,
        6,
        &shared,
        checkpoints,
    );
    drop(read_only);
    assert!(outcome.result.unwrap_err().raw_os_error().is_some());
    let progress = shared.progress(BUS);
    assert!(progress.io_failed && progress.stopping);
    assert_eq!(progress.written, 2);
    assert!(!path.exists());
    assert!(Recovery::open_pending(stage.path()).is_err());
    let live = Recovery::retain(stage, plan, &shared, Some(outcome.digest));
    live.save_as(&path).unwrap();
    assert_eq!(samples(&path), [0.25; 12]);
}
