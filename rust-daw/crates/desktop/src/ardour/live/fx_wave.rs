// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-06/07. The client owns the lifetime of a single, private display WAV.
//! It never enters the session, its Source list or a user-visible tool reply.
use super::*;

#[derive(Clone)]
pub(super) struct Request {
    pub version: engine::Version,
    pub region: String,
    pub frames: u64,
    pub block_size: u32,
    pub channels: usize,
}
pub(super) struct Reply {
    pub request: Request,
    pub file: Result<tempfile::TempDir, String>,
}
impl Request {
    fn render(&self, engine: &mut Engine, s: &State) -> DawResult<tempfile::TempDir> {
        if self.version != s.snap.version
            || self.block_size != s.snap.session.block_size
            || !s.snap.session.transport.stopped
            || s.punch.is_some()
            || s.snap.session.transport.exporting()
        {
            return Err(crate::tr("Состояние сессии изменилось").into());
        }
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder
            .prefix("dawlab-fxw-")
            .rand_bytes(12)
            .tempdir_in("/tmp")?;
        let cache = dir
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(crate::tr("Недоступен кэш волн"))?;
        let meta = engine.analyze_regions(
            &self.version,
            "clip.fx_wave",
            json!({"cache":cache,"region":self.region}),
        )?;
        let path = dir.path().join("display.wav");
        if meta["revision"] != self.version.revision
            || meta["region"] != self.region
            || meta["frames"] != self.frames
            || meta["channels"] != self.channels
            || meta["rate"] != s.model.rate
            || meta["block_size"] != self.block_size
            || !path.symlink_metadata()?.is_file()
        {
            return Err(crate::tr("Параметры волны изменились").into());
        }
        let wav = hound::WavReader::open(path)?;
        if wav.spec().sample_format != hound::SampleFormat::Float
            || wav.spec().bits_per_sample != 32
            || usize::from(wav.spec().channels) != self.channels
            || wav.spec().sample_rate != s.model.rate
            || u64::from(wav.duration()) != self.frames
        {
            return Err(crate::tr("Неполная волна FX").into());
        }
        Ok(dir)
    }
    pub fn run(self, engine: &mut Engine, s: &State) -> Reply {
        let file = self.render(engine, s).map_err(|e| e.to_string());
        Reply {
            request: self,
            file,
        }
    }
}
