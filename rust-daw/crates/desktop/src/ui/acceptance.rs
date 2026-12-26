//! Exercises the same command mapping, preferences and project types as the
//! desktop. No test platform, display, device, timer or audio worker is needed.
use super::{
    input::{Action, Keys, Shortcut},
    layout::{Divider, Layout, Mode, Workspace, content_size},
    session,
};
use daw_lab_core::{Edit, History, Param, Project, pcm_id, subtitles};

fn project() -> Project {
    let source = vec![0.125; 96_000];
    let cues = subtitles::parse(
        "1\n00:00:00,250 --> 00:00:01,000\nДубль А\n\n2\n00:00:00,750 --> 00:00:01,500\nДубль Б",
        48_000,
        source.len() as u64,
    )
    .unwrap();
    Project {
        version: 1,
        pcm: pcm_id(&source),
        frames: source.len() as u64,
        rate: 48_000,
        cues,
        edit: Edit::default(),
    }
}

#[test]
fn scaled_viewports_keep_timeline_and_pinned_master_accessible() {
    // Input sizes are physical. GPUI gives the client logical pixels.
    let mut cases = 0;
    for (px_w, px_h) in [
        (640, 360),
        (1060, 702),
        (1260, 776),
        (1366, 768),
        (1537, 865),
        (1920, 1080),
        (2560, 1440),
        (3840, 2016),
    ] {
        for scale in [1., 1.25, 1.5, 2.] {
            let w = px_w as f32 / scale;
            let h = px_h as f32 / scale;
            let (width, height) = content_size(w, h);
            assert_eq!(width, w.max(1060.));
            assert_eq!(height, h.max(702.));
            for mode in [Mode::Editor, Mode::Mixer, Mode::Split] {
                for flags in 0..16 {
                    for size in [0, 216, u16::MAX] {
                        let saved = Layout {
                            mode,
                            inspector: flags & 1 != 0,
                            regions: flags & 2 != 0,
                            regions_left: flags & 4 != 0,
                            mixer_top: flags & 8 != 0,
                            strip: size,
                            list: size,
                            routes: size,
                            mixer: size,
                        };
                        let fit = saved.fitted(w, h);
                        assert_eq!(fit.fitted(w, h), fit);
                        let strip = if fit.inspector {
                            f32::from(fit.strip) + 6.
                        } else {
                            0.
                        };
                        let list = if fit.regions {
                            f32::from(fit.list) + 6.
                        } else {
                            0.
                        };
                        let editor = fit.editor_width(w);
                        assert!((editor + strip + list + 6. - width).abs() < 0.001);
                        let wave = editor - 184. - 2.;
                        assert!(wave >= 234.);
                        let left = 3. + strip + if fit.regions_left { list } else { 0. } + 186.;
                        let scroll_x = width - w;
                        // GPUI canvas bounds are relative to the window after scrolling.
                        // Map the same visible sample through physical pointer coordinates.
                        for scroll in [0., scroll_x] {
                            let origin = left - scroll;
                            let visible_start = origin.max(0.);
                            let visible_end = (origin + wave).min(w);
                            if visible_end > visible_start {
                                let x = (visible_start + visible_end) / 2.;
                                let physical = (x * scale).round();
                                let frame = session::timeline_frame(
                                    physical / scale,
                                    (origin, wave),
                                    0.,
                                    96_000.,
                                    96_000,
                                );
                                let projected = (origin + frame as f32 * wave / 96_000.) * scale;
                                assert!((projected - physical).abs() <= 1.);
                            }
                        }
                        if mode != Mode::Editor {
                            let master = width - 3. - 118. - scroll_x;
                            assert!(master >= 0. && master + 118. <= w);
                        }
                        match mode {
                            Mode::Mixer => {
                                assert!(width - 18. - 354. - f32::from(fit.routes) >= 460.)
                            }
                            Mode::Split => {
                                // Conservative budget for decorations, transport and status.
                                let tracks = height - 159. - 6. - f32::from(fit.mixer);
                                assert!(tracks >= 325.);
                                let mixer_y = if fit.mixer_top { 0. } else { tracks + 6. };
                                let tracks_y = if fit.mixer_top {
                                    f32::from(fit.mixer) + 6.
                                } else {
                                    0.
                                };
                                if fit.mixer_top {
                                    assert_eq!(tracks_y - mixer_y, f32::from(fit.mixer) + 6.);
                                } else {
                                    assert_eq!(mixer_y - tracks_y, tracks + 6.);
                                }
                                assert!(width - 6. - strip - 354. - 9. >= 460.);
                            }
                            Mode::Editor => assert!(height - 159. >= 413. + 65.),
                        }
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 4608);
}

#[test]
fn logical_pointer_coordinates_match_at_all_scales() {
    for dpi in [1., 1.25, 1.5, 2.] {
        let start = 186. * dpi;
        let width = 448. * dpi;
        let frame = |x: f32| {
            session::timeline_frame(x / dpi, (start / dpi, width / dpi), 0., 96_000., 96_000)
        };
        assert_eq!(frame(start - 1.), 0);
        assert_eq!(frame(start), 0);
        assert_eq!(frame(start + width / 2.), 48_000);
        assert_eq!(frame(start + width), 95_999);
        assert_eq!(frame(start + width + 1.), 95_999);
        assert_eq!(
            session::timeline_frame(410., (186., 448.), 12_000., 24_000., 96_000),
            24_000
        );
        let mut layout = Layout::default();
        for left in [false, true] {
            layout.regions_left = left;
            layout.mixer_top = left;
            let delta = if left { 24. * dpi } else { -24. * dpi };
            let list = layout.resized(Divider::Regions, delta / dpi, 1400., 960.);
            let mixer = list.resized(Divider::Mixer, delta / dpi, 1400., 960.);
            assert_eq!(
                (mixer.list, mixer.mixer),
                (layout.list + 24, layout.mixer + 24)
            );
        }
    }
}

#[test]
fn hotkeys_round_trip_with_docked_sections_and_a_real_project_edit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config/layout.json");
    let mut status = String::new();
    let mut view = Workspace::open(Some(path.clone()), false, &mut status);
    assert_eq!(view.panel, "editor");
    assert!(!path.exists());
    let mut project = project();
    assert_eq!(session::initial_frame(&project, 96_000), Ok(12_000));
    let mut history = History::default();
    let selected = session::step(0, 1, project.cues.len()).unwrap();
    let cue = project.cues[selected].clone();
    history.apply(&mut project.edit, |edit| edit.adjust(&cue, Param::Gain, 3));
    let saved = project.json();
    view.layout.regions = true;
    view.layout.regions_left = true;
    view.layout.mixer_top = true;
    for divider in [
        Divider::Strip,
        Divider::Regions,
        Divider::Routes,
        Divider::Mixer,
    ] {
        view.layout = view.layout.resized(divider, 32., 1400., 960.);
    }
    let expected = view.layout;
    for (key, mode) in [
        ("f5", Mode::Split),
        ("f4", Mode::Mixer),
        ("f3", Mode::Editor),
        ("f5", Mode::Split),
    ] {
        let Shortcut::Workspace(command) = Keys::default().resolve(key) else {
            panic!("missing {key}")
        };
        view.select(command, &mut status);
        assert_eq!(view.panel, mode.id());
        view = Workspace::open(Some(path.clone()), false, &mut status);
        assert_eq!(view.panel, mode.id());
        assert_eq!(view.layout, Layout { mode, ..expected });
        assert!(status.is_empty());
    }
    let profile = std::fs::read_to_string(&path).unwrap();
    assert!(!profile.contains("Дубль") && !profile.contains(&project.pcm));
    let video = Workspace::open(Some(path.clone()), true, &mut status);
    assert_eq!(video.panel, "video");
    assert_eq!(video.layout, view.layout);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), profile);
    let restored = Project::from_json(&saved, &project.pcm, project.rate, project.frames).unwrap();
    assert_eq!(restored.cues[selected], cue);
    assert_eq!(restored.edit.local_db(&cue, Param::Gain), 3);
    assert_eq!(
        session::playback_cues(&restored.cues, cue.start).0,
        "Дубль А  /  Дубль Б"
    );
    history.undo(&mut project.edit);
    assert_eq!(project.edit, Edit::default());
    history.redo(&mut project.edit);
    assert_eq!(project.json(), saved);
}

#[test]
fn shortcut_priority_and_key_repeat() {
    use Action::*;
    use Shortcut::*;
    let normal = Keys::default();
    let held = Keys {
        held: true,
        ..normal
    };
    let text = Keys {
        writing: true,
        ..normal
    };
    let drag = Keys {
        dragging: true,
        ..normal
    };
    for key in ["f3", "f4", "f5"] {
        for context in [
            held,
            drag,
            Keys {
                shift: true,
                ..normal
            },
            Keys {
                command_modifier: true,
                ..normal
            },
        ] {
            assert_eq!(context.resolve(key), Ignore);
        }
        assert_eq!(text.resolve(key), Text);
    }
    for (key, action) in [("space", Play), ("l", Loop), ("f", Zoom)] {
        assert_eq!(normal.resolve(key), Run(action));
        assert_eq!(held.resolve(key), Ignore);
        assert_eq!(text.resolve(key), Text);
    }
    assert_eq!(normal.resolve("escape"), ClearSelection);
    assert_eq!(drag.resolve("escape"), CancelGesture);
    assert_eq!(drag.resolve("space"), Run(Play));
    assert_eq!(
        Keys {
            writing: true,
            ..drag
        }
        .resolve("space"),
        Ignore
    );
    assert_eq!(text.resolve("escape"), Text);
    assert_eq!(normal.resolve("f2"), Run(Rename));
    assert_eq!(normal.resolve("/"), Run(Find));
    assert_eq!(normal.resolve("z"), Run(Undo));
    assert_eq!(
        Keys {
            shift: true,
            ..normal
        }
        .resolve("z"),
        Run(Redo)
    );
    assert_eq!(normal.resolve("1"), Run(Focus(Param::Gain)));
    assert_eq!(normal.resolve("2"), Run(Focus(Param::Drive)));
    assert_eq!(held.resolve("right"), Run(Step(1)));
    assert_eq!(normal.resolve("left"), Run(Step(-1)));
    assert_eq!(normal.resolve("+"), Run(Level(1)));
    assert_eq!(normal.resolve("-"), Run(Level(-1)));
    assert_eq!(normal.resolve("f12"), Ignore);
}

#[test]
fn empty_or_inconsistent_session_stops_before_transport() {
    let mut p = project();
    assert_eq!(session::step(0, -1, p.cues.len()), Some(0));
    assert_eq!(session::step(1, 1, p.cues.len()), Some(1));
    assert!(session::initial_frame(&p, 95_999).is_err());
    p.cues.clear();
    assert!(session::initial_frame(&p, 96_000).is_err());
    assert!(Project::from_json(&p.json(), &p.pcm, p.rate, p.frames).is_err());
    assert!(subtitles::parse("", p.rate, p.frames).is_err());
    assert_eq!(session::step(0, 1, 0), None);
    assert_eq!(session::step(0, -1, 0), None);
    assert_eq!(session::playback_cues(&p.cues, 0), (String::new(), None));
    p.frames = 0;
    assert!(session::initial_frame(&p, 0).is_err());
    assert_eq!(session::timeline_frame(0., (0., 0.), 0., 0., 0), 0);
    let mut p = project();
    p.cues[0].end = 0;
    assert!(session::initial_frame(&p, 96_000).is_err());
    p.cues[0].end = 48_000;
    p.rate = 0;
    assert!(session::initial_frame(&p, 96_000).is_err());
}

#[test]
fn unsupported_profile_survives_hotkeys_until_explicit_reset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("layout.json");
    let mut status = String::new();
    let future = br#"{"version":42,"mode":"mixer"}"#;
    std::fs::write(&path, future).unwrap();
    let mut view = Workspace::open(Some(path.clone()), false, &mut status);
    assert_eq!(view.layout, Layout::default());
    assert!(!status.is_empty());
    view.select(Mode::Split, &mut status);
    assert_eq!(view.panel, "split");
    assert_eq!(std::fs::read(&path).unwrap(), future);
    view.reset(Some(path.clone()), &mut status);
    assert_eq!(view.panel, "editor");
    assert_eq!(Layout::load(&path).unwrap(), Layout::default());
}

#[test]
fn one_frame_source_clamps_navigation_at_both_ends() {
    let mut p = project();
    p.frames = 1;
    p.pcm = pcm_id(&[0.]);
    p.cues.truncate(1);
    p.cues[0].start = 0;
    p.cues[0].end = 1;
    assert_eq!(session::initial_frame(&p, 1), Ok(0));
    assert_eq!(session::step(0, isize::MAX, 1), Some(0));
    assert_eq!(session::step(0, isize::MIN, 1), Some(0));
    for x in [-1., 0., 1., 2000.] {
        assert_eq!(session::timeline_frame(x, (0., 1.), 0., 1., 1), 0);
    }
    assert_eq!(session::playback_cues(&p.cues, 0).0, "Дубль А");
    assert_eq!(session::playback_cues(&p.cues, 1), (String::new(), None));
}

#[test]
fn write_failure_keeps_the_active_view_and_reports_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    let path = blocker.join("layout.json");
    let mut status = String::new();
    let mut view = Workspace::open(Some(path), false, &mut status);
    assert!(status.is_empty());
    std::fs::write(&blocker, b"keep").unwrap();
    view.select(Mode::Mixer, &mut status);
    assert_eq!(view.panel, "mixer");
    assert_eq!(view.layout.mode, Mode::Mixer);
    assert!(status.contains("Не удалось сохранить"));
    assert_eq!(std::fs::read(blocker).unwrap(), b"keep");
}
