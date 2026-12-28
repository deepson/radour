//! Window preferences only. No project, device or transport state belongs here.
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum Mode {
    #[default]
    Editor,
    Mixer,
    Split,
}

impl Mode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::Mixer => "mixer",
            Self::Split => "split",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        [Self::Editor, Self::Mixer, Self::Split]
            .into_iter()
            .find(|mode| mode.id() == id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Divider {
    Strip,
    Regions,
    Mixer,
    Routes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub mode: Mode,
    pub inspector: bool,
    pub regions: bool,
    pub regions_left: bool,
    pub mixer_top: bool,
    pub strip: u16,
    pub list: u16,
    pub mixer: u16,
    pub routes: u16,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            mode: Mode::Editor,
            inspector: true,
            regions: false,
            regions_left: false,
            mixer_top: false,
            strip: 120,
            list: 238,
            mixer: 216,
            routes: 196,
        }
    }
}

impl Layout {
    // At 1060 logical pixels keep at least 420 for headers + wave, or 460 for
    // the mixer preview. Never overwrite a larger display's saved preferences.
    pub fn fitted(mut self, width: f32, height: f32) -> Self {
        let (width, height) = content_size(width, height);
        self.strip = self.strip.clamp(118, 224);
        self.list = self.list.clamp(200, self.max_list(width));
        self.routes = self.routes.clamp(160, Self::max_routes(width));
        self.mixer = self.mixer.clamp(174, Self::max_mixer(height));
        self
    }

    pub fn editor_width(self, window: f32) -> f32 {
        let left = if self.inspector { self.strip + 6 } else { 0 };
        let list = if self.regions { self.list + 6 } else { 0 };
        (window.max(MIN_WIDTH) - 6. - f32::from(left + list)).max(0.)
    }

    fn max_list(self, width: f32) -> u16 {
        let occupied = if self.inspector { self.strip + 6 } else { 0 };
        (width as u16)
            .saturating_sub(occupied + 432)
            .clamp(200, 540)
    }

    fn max_routes(width: f32) -> u16 {
        (width as u16).saturating_sub(850).clamp(160, 360)
    }

    fn max_mixer(height: f32) -> u16 {
        // Reserve window chrome, the handle and a usable editor above the dock.
        (height as u16).saturating_sub(490).clamp(174, 900)
    }

    pub fn resized(self, divider: Divider, delta: f32, width: f32, height: f32) -> Self {
        let (width, height) = content_size(width, height);
        let fit = self.fitted(width, height);
        let mut next = self;
        let distance = delta.round();
        if !distance.is_finite() || distance == 0. {
            return self;
        }
        let adjust = |initial: u16, grows: bool| {
            (initial as f32 + if grows { distance } else { -distance }) as u16
        };
        match divider {
            Divider::Strip => next.strip = adjust(fit.strip, true).clamp(118, 224),
            Divider::Regions => {
                next.list = adjust(fit.list, self.regions_left).clamp(200, fit.max_list(width))
            }
            Divider::Mixer => {
                next.mixer = adjust(fit.mixer, self.mixer_top).clamp(174, Self::max_mixer(height))
            }
            Divider::Routes => {
                next.routes = adjust(fit.routes, true).clamp(160, Self::max_routes(width))
            }
        }
        // An outward drag at the viewport limit has not moved the handle.
        if next.fitted(width, height) == fit {
            self
        } else {
            next
        }
    }

    pub fn json(self) -> Value {
        json!({
            "version": 1, "mode": self.mode.id(),
            "inspector": self.inspector, "regions": self.regions,
            "regions_left": self.regions_left, "mixer_top": self.mixer_top,
            "strip": self.strip, "list": self.list, "mixer": self.mixer, "routes": self.routes
        })
    }

    fn decode(value: Value) -> Option<Self> {
        if value["version"] != 1 {
            return None;
        }
        let number = |name: &str| u16::try_from(value[name].as_u64()?).ok();
        let layout = Self {
            mode: Mode::parse(value["mode"].as_str()?)?,
            inspector: value["inspector"].as_bool()?,
            regions: value["regions"].as_bool()?,
            regions_left: value["regions_left"].as_bool()?,
            mixer_top: value["mixer_top"].as_bool()?,
            strip: number("strip")?,
            list: number("list")?,
            mixer: number("mixer")?,
            routes: number("routes")?,
        };
        Some(layout.fitted(f32::MAX, f32::MAX))
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let file = match std::fs::File::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        let mut bytes = Vec::new();
        file.take(4097).read_to_end(&mut bytes)?;
        if bytes.len() <= 4096
            && let Ok(data) = serde_json::from_slice(&bytes)
            && let Some(layout) = Self::decode(data)
        {
            return Ok(layout);
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr("Повреждённая или неизвестная раскладка"),
        ))
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        writeln!(file, "{}", self.json())?;
        file.persist(path)?;
        Ok(())
    }
}

pub fn config_path() -> Option<PathBuf> {
    let dir = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let root = dir("XDG_CONFIG_HOME").or_else(|| dir("HOME").map(|p| p.join(".config")))?;
    Some(root.join("daw-lab/layout-v1.json"))
}

/// Logical minimum already used by WindowOptions. A tiling manager or a DPI
/// transition can still deliver a smaller viewport.
pub const MIN_WIDTH: f32 = 1060.;
pub const MIN_HEIGHT: f32 = 702.;

pub fn content_size(width: f32, height: f32) -> (f32, f32) {
    (width.max(MIN_WIDTH), height.max(MIN_HEIGHT))
}

pub struct Workspace {
    pub panel: String,
    pub layout: Layout,
    path: Option<PathBuf>,
}

impl Workspace {
    pub fn open(mut path: Option<PathBuf>, video: bool, status: &mut String) -> Self {
        let layout = match path.as_deref().map(Layout::load) {
            Some(Ok(layout)) => layout,
            Some(Err(e)) => {
                *status = crate::i18n::message(
                    "Раскладка · {e}. Для перезаписи нажми «Сброс вида»",
                    &[format_args!("{e}")],
                );
                path = None;
                Layout::default()
            }
            None => {
                *status = crate::tr("Нет каталога для сохранения раскладки").into();
                Layout::default()
            }
        };
        Self {
            panel: if video { "video" } else { layout.mode.id() }.into(),
            layout,
            path,
        }
    }

    pub fn save(&self, status: &mut String) {
        if let Some(path) = &self.path {
            if let Err(e) = self.layout.save(path) {
                *status = crate::i18n::message(
                    "Не удалось сохранить раскладку · {e}",
                    &[format_args!("{e}")],
                );
            }
        } else {
            *status =
                crate::tr("Раскладка только в памяти. Для повторной записи нажми «Сброс вида»")
                    .into();
        }
    }

    pub fn select(&mut self, mode: Mode, status: &mut String) {
        self.panel = mode.id().into();
        self.layout.mode = mode;
        self.save(status);
    }

    pub fn reset(&mut self, path: Option<PathBuf>, status: &mut String) {
        self.path = path;
        self.layout = Layout::default();
        *status = crate::tr("Восстановлен вид по умолчанию").into();
        self.select(Mode::Editor, status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_of_project_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile/layout.json");
        assert_eq!(Layout::load(&path).unwrap(), Layout::default());
        let mut layout = Layout {
            inspector: false,
            regions: true,
            regions_left: true,
            mixer_top: true,
            strip: 170,
            list: 378,
            mixer: 304,
            routes: 251,
            ..Layout::default()
        };
        for mode in [Mode::Mixer, Mode::Split, Mode::Editor] {
            layout.mode = mode;
            layout.save(&path).unwrap();
            assert_eq!(Layout::load(&path).unwrap(), layout);
            assert_eq!(
                std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
                1
            );
        }
        assert_eq!(Mode::parse("video"), None);
    }

    #[test]
    fn invalid_preferences_never_partially_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        for bad in ["{".into(), "{}".into(), " ".repeat(4097)] {
            std::fs::write(&path, &bad).unwrap();
            assert_eq!(
                Layout::load(&path).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
        for (key, bad) in [
            ("mode", json!("other")),
            ("version", json!(2)),
            ("list", json!(-1)),
            ("mixer", json!(65536)),
            ("inspector", json!(1)),
        ] {
            let mut data = Layout::default().json();
            data[key] = bad;
            assert_eq!(Layout::decode(data), None);
        }
        assert!(Layout::default().save(&path.join("nested")).is_err());
    }

    #[test]
    fn handles_follow_the_docked_edge() {
        let mut layout = Layout::default();
        let grow = |l: Layout, d| l.resized(d, 24., 1400., 960.);
        assert_eq!(grow(layout, Divider::Strip).strip, layout.strip + 24);
        assert_eq!(grow(layout, Divider::Routes).routes, layout.routes + 24);
        for sign in [-1, 1] {
            layout.mixer_top = sign == 1;
            layout.regions_left = sign == 1;
            assert_eq!(
                grow(layout, Divider::Regions).list as i32,
                layout.list as i32 + sign * 24
            );
            assert_eq!(
                grow(layout, Divider::Mixer).mixer as i32,
                layout.mixer as i32 + sign * 24
            );
        }
    }

    #[test]
    fn outward_drag_at_window_limit_keeps_large_display_preferences() {
        let layout = Layout {
            list: 540,
            mixer: 600,
            routes: 350,
            regions: true,
            ..Layout::default()
        };
        for (divider, delta) in [
            (Divider::Routes, 12.),
            (Divider::Regions, -12.),
            (Divider::Mixer, -12.),
        ] {
            assert_eq!(layout.resized(divider, delta, 1060., 702.), layout);
            assert_ne!(layout.resized(divider, -delta, 1060., 702.), layout);
        }
    }

    #[test]
    fn small_windows_clamp_without_changing_other_preferences() {
        let layout = Layout {
            regions: true,
            list: 540,
            mixer: 600,
            routes: 350,
            strip: 224,
            ..Layout::default()
        };
        let fit = layout.fitted(1060., 702.);
        assert_eq!(fit.editor_width(1060.), 420.);
        for inspector in [true, false] {
            for regions in [true, false] {
                for width in [1060., 1260., 1920.] {
                    let l = Layout {
                        inspector,
                        regions,
                        ..layout
                    }
                    .fitted(width, 702.);
                    assert!(l.editor_width(width) >= 420.);
                }
            }
        }
        assert!(fit.mixer + 490 <= 702);
        assert_eq!(layout.resized(Divider::Mixer, 0., 1060., 702.), layout);
        let drag = layout.resized(Divider::Mixer, 10., 1060., 702.);
        assert_eq!(drag.mixer, fit.mixer - 10);
        assert_eq!(drag.list, 540);
        assert_eq!(layout.fitted(1920., 1200.), layout);
        for size in [0., 1., 700., 1060., 1920., 4096.] {
            for d in [
                Divider::Mixer,
                Divider::Strip,
                Divider::Regions,
                Divider::Routes,
            ] {
                for delta in [-100000., 100000.] {
                    let result = layout.resized(d, delta, size, size).fitted(size, size);
                    assert_eq!(result, result.fitted(size, size));
                }
            }
        }
        assert!(config_path().is_none_or(|p| p.is_absolute()));
    }
}
