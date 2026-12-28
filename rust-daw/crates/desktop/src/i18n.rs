// SPDX-License-Identifier: GPL-3.0-or-later
//! OPS-03. Translate application-owned copy at the source, before GPUI shapes
//! text. Never look up arbitrary rendered text, session data or keyboard IDs.
use std::{
    collections::HashMap,
    fmt::{Arguments, Write as _},
    io::{self, Write},
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

struct Catalog {
    code: &'static str,
    name: &'static str,
    json: &'static str,
    strings: OnceLock<HashMap<String, String>>,
}

impl Catalog {
    const fn new(code: &'static str, name: &'static str, json: &'static str) -> Self {
        Self {
            code,
            name,
            json,
            strings: OnceLock::new(),
        }
    }

    fn translations(&self) -> &HashMap<String, String> {
        self.strings
            .get_or_init(|| serde_json::from_str(self.json).unwrap_or_default())
    }
}

macro_rules! catalog {
    ($lang:literal, $name:literal) => {
        Catalog::new(
            $lang,
            $name,
            include_str!(concat!("../locales/", $lang, ".json")),
        )
    };
}

static LANGUAGES: [Catalog; 21] = [
    Catalog::new("ru", "Русский", "{}"),
    catalog!("en", "English"),
    catalog!("cs", "Čeština"),
    catalog!("de", "Deutsch"),
    catalog!("es", "Español"),
    catalog!("fr", "Français"),
    catalog!("hi", "हिन्दी"),
    catalog!("id", "Bahasa Indonesia"),
    catalog!("it", "Italiano"),
    catalog!("ja", "日本語"),
    catalog!("ko", "한국어"),
    catalog!("nl", "Nederlands"),
    catalog!("pl", "Polski"),
    catalog!("pt", "Português"),
    catalog!("ro", "Română"),
    catalog!("sv", "Svenska"),
    catalog!("th", "ไทย"),
    catalog!("tr", "Türkçe"),
    catalog!("uk", "Українська"),
    catalog!("vi", "Tiếng Việt"),
    catalog!("zh", "简体中文"),
];

const ENGLISH: usize = 1;
const AUTO: usize = LANGUAGES.len();
// Atomic selection only. Tables remain valid across redraws and detached windows.
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static SYSTEM: OnceLock<usize> = OnceLock::new();

fn index(tag: &str) -> Option<usize> {
    let code = tag.trim().split(['.', '-', '_', '@']).next()?;
    LANGUAGES
        .iter()
        .position(|l| l.code.eq_ignore_ascii_case(code))
}

fn system_locale(get: impl Fn(&str) -> Option<String>) -> usize {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(get)
        .find(|v| !v.trim().is_empty())
        .and_then(|v| index(&v))
        .unwrap_or(ENGLISH)
}

fn choice(tag: &str) -> Option<usize> {
    if tag.trim().eq_ignore_ascii_case("auto") {
        Some(AUTO)
    } else {
        index(tag)
    }
}

fn effective(id: usize) -> usize {
    if id == AUTO {
        *SYSTEM.get().unwrap_or(&ENGLISH)
    } else {
        id
    }
}

fn activate(id: usize) {
    // Parse once on startup or user action, outside any audio processing.
    LANGUAGES[effective(id)].translations();
    CURRENT.store(id, Ordering::Relaxed);
}

fn preference() -> Option<std::path::PathBuf> {
    crate::ui::layout::config_path().map(|p| p.with_file_name("language"))
}

pub fn init() {
    SYSTEM.get_or_init(|| system_locale(|name| std::env::var(name).ok()));
    let requested = std::env::var("RADOUR_LANGUAGE")
        .ok()
        .and_then(|v| choice(&v));
    let selected = requested.or_else(|| {
        let saved = std::fs::read_to_string(preference()?).ok()?;
        choice(&saved)
    });
    activate(selected.unwrap_or(AUTO));
}

fn save(path: &Path, id: usize) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(
        tmp,
        "{}",
        if id == AUTO {
            "auto"
        } else {
            LANGUAGES[id].code
        }
    )?;
    tmp.persist(path)?;
    Ok(())
}

pub fn select(id: usize) -> io::Result<()> {
    if id > AUTO {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    save(&preference().ok_or(io::ErrorKind::NotFound)?, id)?;
    activate(id);
    Ok(())
}

pub fn options() -> impl Iterator<Item = (usize, &'static str, bool)> {
    let current = CURRENT.load(Ordering::Relaxed);
    std::iter::once((AUTO, tr("Как в системе"), current == AUTO)).chain(
        LANGUAGES
            .iter()
            .enumerate()
            .map(move |(i, l)| (i, l.name, current == i)),
    )
}

pub fn code() -> &'static str {
    LANGUAGES[effective(CURRENT.load(Ordering::Relaxed))].code
}

fn translated(id: usize, key: &'static str) -> &'static str {
    if id == 0 {
        return key;
    }
    LANGUAGES[id]
        .translations()
        .get(key)
        .or_else(|| LANGUAGES[ENGLISH].translations().get(key))
        .map_or(key, String::as_str)
}

#[inline]
pub fn tr(key: &'static str) -> &'static str {
    translated(effective(CURRENT.load(Ordering::Relaxed)), key)
}

/// Arguments have already been type-checked by format_args!. Catalogs retain
/// their original field names and order. Never interpret braces inside a value.
pub fn message(template: &'static str, fields: &[Arguments<'_>]) -> String {
    let mut rest = tr(template);
    let mut out = String::with_capacity(rest.len());
    for field in fields {
        let Some((before, after)) = rest.split_once('{') else {
            break;
        };
        let Some((_, tail)) = after.split_once('}') else {
            break;
        };
        out.push_str(before);
        out.write_fmt(*field).expect("formatting into String");
        rest = tail;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_system_and_region_variants() {
        for (locale, expected) in [
            ("pt_BR.UTF-8", "pt"),
            ("zh-Hans-CN", "zh"),
            ("UK_ua", "uk"),
            ("ru_RU@x", "ru"),
            ("C", "en"),
            ("unknown", "en"),
        ] {
            assert_eq!(
                LANGUAGES[system_locale(|_| Some(locale.into()))].code,
                expected
            );
        }
        let selected = system_locale(|name| {
            Some(
                match name {
                    "LC_ALL" => "",
                    "LC_MESSAGES" => "de_DE",
                    _ => "ru",
                }
                .into(),
            )
        });
        assert_eq!(LANGUAGES[selected].code, "de");
        assert_eq!(system_locale(|_| None), ENGLISH);
        assert_eq!(system_locale(|_| Some("  ".into())), ENGLISH);
        for (locale, expected) in [("ja_JP.UTF-8", "ja"), ("C.UTF-8", "en"), ("xx", "en")] {
            let selected =
                system_locale(|name| Some(if name == "LC_ALL" { locale } else { "ru" }.into()));
            assert_eq!(LANGUAGES[selected].code, expected);
        }
        assert_eq!(choice("auto\n"), Some(AUTO));
        assert_eq!(choice("../../en"), None);
    }

    #[test]
    fn persists_only_the_language_code() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("profile/language");
        save(&file, index("ja").unwrap()).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "ja\n");
        save(&file, AUTO).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "auto\n");
        assert!(select(usize::MAX).is_err());
    }

    #[test]
    fn every_translation_keeps_its_fields() {
        fn fields(v: &str) -> Vec<&str> {
            v.split('{')
                .skip(1)
                .map(|p| p.split_once('}').unwrap().0)
                .collect()
        }
        let base = LANGUAGES[ENGLISH].translations();
        assert!(base.len() > 3000);
        assert_eq!(LANGUAGES.len(), 21);
        for (i, c) in LANGUAGES.iter().enumerate().skip(1) {
            assert_eq!(index(c.code), Some(i));
            let m = c.translations();
            assert_eq!(m.len(), base.len(), "{}", c.code);
            for k in base.keys() {
                let v = &m[k];
                assert!(!v.trim().is_empty(), "{} {k}", c.code);
                assert_eq!(fields(k), fields(v), "{} {k} => {v}", c.code);
                assert_eq!(
                    k.matches('}').count(),
                    v.matches('}').count(),
                    "{} {k}",
                    c.code
                );
            }
            assert_ne!(translated(i, "Язык"), "Язык");
        }
        assert_eq!(translated(ENGLISH, "Дорожка"), "Track");
        assert_eq!(translated(ENGLISH, "missing key"), "missing key");
    }

    #[test]
    fn user_names_and_formatting_remain_literal() {
        let name = "Дорожка {file} · 录音";
        assert_eq!(
            message(
                "Вход {} · {}",
                &[format_args!("{name}"), format_args!("{:+.1}", 3.456)]
            ),
            "Вход Дорожка {file} · 录音 · +3.5"
        );
    }
}
