// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::loudness::{LoudnessError::*, edges::*};

#[path = "support/realtime.rs"]
mod realtime;

fn analyze(channels: u16, settings: EdgeSettings, pcm: &[f32]) -> EdgeReport {
    let mut m = EdgeAnalyzer::new(48000, channels, settings).unwrap();
    m.push_interleaved(pcm).unwrap();
    m.finish().unwrap()
}

#[test]
fn raw_silence_groups_margins_and_padding_have_distinct_positions() {
    let settings = EdgeSettings {
        threshold_dbfs: -60.0,
        min_active: 3,
        hold: 2,
        pre_roll: 2,
        tail: 2,
        pad_before: 3,
        pad_after: 4,
    };
    let mut pcm = [0.0; 27];
    pcm[0] = 0.001;
    pcm[1] = -0.001;
    for i in [2, 6, 7, 10, 15, 20, 21, 22, 26] {
        pcm[i] = -0.001_f32.next_up();
    }
    pcm[14] = -0.0008;
    pcm[15] = 1.0;

    let report = analyze(1, settings, &pcm);
    assert_eq!(report.status, EdgeStatus::Signal);
    assert_eq!((report.leading_silence, report.trailing_silence), (2, 0));
    assert_eq!(report.above_threshold_frames, 9);
    assert_eq!(report.ignored_active_frames, 3);
    assert_eq!(
        (report.signal_start, report.signal_end),
        (Some(6), Some(23))
    );
    let plan = report.plan.unwrap();
    assert_eq!(
        plan,
        EdgePlan {
            source_start: 4,
            source_end: 25,
            kept_frames: 21,
            pre_roll_kept: 2,
            tail_kept: 2,
            tail_missing: 0,
            output_frames: 28,
        }
    );
    let mut output = vec![0.0; plan.output_frames as usize];
    let start = settings.pad_before as usize;
    output[start..start + plan.kept_frames as usize]
        .copy_from_slice(&pcm[plan.source_start as usize..plan.source_end as usize]);
    assert_eq!(&output[..3], &[0.0; 3]);
    assert_eq!(&output[3..24], &pcm[4..25]);
    assert_eq!(&output[24..], &[0.0; 4]);
    assert_eq!(output[13], -0.0008); // quiet internal sound
    assert_eq!(output[14], 1.0); // isolated internal transient

    let json = serde_json::to_value(report).unwrap();
    assert_eq!(json["status"], "signal");
    assert_eq!(json["settings"]["pad_after"], 4);
    assert_eq!(json["plan"]["source_end"], 25);
}

#[test]
fn empty_silence_and_a_click_have_no_automatic_cut_or_padding_plan() {
    let settings = EdgeSettings {
        pad_before: 99,
        pad_after: 56,
        ..EdgeSettings::voice(48000)
    };
    for (pcm, status, label) in [
        (&[][..], EdgeStatus::Empty, "empty"),
        (&[0.0, -0.0, 0.00099], EdgeStatus::Silence, "silence"),
        (
            &[0.0, 3.0, -3.0, 0.0, 0.0],
            EdgeStatus::Unconfirmed,
            "unconfirmed",
        ),
    ] {
        let r = analyze(1, settings, pcm);
        let n = pcm.len() as u64;
        assert_eq!(r.frames, n);
        assert_eq!(r.status, status);
        assert_eq!(r.signal_start, None);
        assert_eq!(r.signal_end, None);
        assert_eq!(r.plan, None);
        assert_eq!(r.ignored_active_frames, r.above_threshold_frames);
        if r.status == EdgeStatus::Unconfirmed {
            assert_eq!((r.leading_silence, r.trailing_silence), (1, 2));
            assert_eq!(r.ignored_active_frames, 2);
        } else {
            assert_eq!((r.leading_silence, r.trailing_silence), (n, n));
            assert_eq!(r.ignored_active_frames, 0);
        }
        let json = serde_json::to_value(r).unwrap();
        assert_eq!(json["status"], label);
        assert!(json["plan"].is_null());
    }
}

#[test]
fn one_frame_counts_once_regardless_of_channel_count_and_phase() {
    let settings = EdgeSettings {
        threshold_dbfs: -320.0,
        ..Default::default()
    };
    let mut planes = [[0.0; 9]; 64];
    planes[63][1] = -f32::MIN_POSITIVE;
    planes[0][3] = 0.5;
    planes[1][3] = -0.5;
    for data in &mut planes {
        data[8] = f32::MAX;
    }
    let mut m = EdgeAnalyzer::new(384000, 64, settings).unwrap();
    m.push_planar(&planes.each_ref().map(|p| p.as_slice()))
        .unwrap();
    let r = m.finish().unwrap();
    assert_eq!(r.above_threshold_frames, 3);
    assert_eq!((r.signal_start, r.signal_end), (Some(1), Some(9)));
    assert_eq!((r.leading_silence, r.trailing_silence), (1, 0));
    let tiny = [0.0, f32::MIN_POSITIVE, -0.0];
    assert_eq!(analyze(1, settings, &tiny).plan.unwrap().kept_frames, 1);
    assert_eq!(
        analyze(1, EdgeSettings::default(), &tiny).status,
        EdgeStatus::Silence
    );
}

#[test]
fn all_ten_frame_activity_patterns_match_an_offline_partition() {
    // The oracle groups explicit indices in one pass over the whole vector.
    // The detector receives one frame per call, including known silent gaps.
    for mask in 0..1024_u32 {
        let indices: Vec<u64> = (0..10).filter(|&i| mask & (1 << i) != 0).collect();
        for min_active in 1..=4 {
            for hold in 0..=3 {
                let mut m = EdgeAnalyzer::new(
                    8000,
                    1,
                    EdgeSettings {
                        min_active,
                        hold,
                        ..Default::default()
                    },
                )
                .unwrap();
                for i in 0..10 {
                    if mask & (1 << i) == 0 {
                        m.push_silence(1).unwrap();
                    } else {
                        m.push_planar(&[&[0.5]]).unwrap();
                    }
                }
                let r = m.finish().unwrap();
                let confirmed: Vec<u64> = indices
                    .chunk_by(|a, b| b - a - 1 <= hold)
                    .filter(|g| g.len() as u64 >= min_active)
                    .flatten()
                    .copied()
                    .collect();
                assert_eq!(r.signal_start, confirmed.first().copied());
                assert_eq!(r.signal_end, confirmed.last().map(|x| x + 1));
                assert_eq!(
                    r.ignored_active_frames,
                    (indices.len() - confirmed.len()) as u64
                );
                assert_eq!(r.leading_silence, indices.first().copied().unwrap_or(10));
                assert_eq!(r.trailing_silence, indices.last().map_or(10, |&i| 9 - i));
            }
        }
    }
}

#[test]
fn any_pcm_partition_or_channel_layout_preserves_the_same_edges() {
    let mut left = vec![0.0; 32217];
    let mut right = left.clone();
    left[7] = 1.0;
    right[511..1200].fill(-0.2);
    left[1203..4096].fill(0.25);
    for i in (26001..28211).step_by(5) {
        right[i] = -0.04;
    }
    left[32216] = -1.0;
    let input: Vec<_> = left
        .iter()
        .zip(&right)
        .flat_map(|(&a, &b)| [a, b])
        .collect();
    for rate in [8000, 44100, 47999, 48000, 96000, 192000, 384000] {
        let s = EdgeSettings::voice(rate);
        assert_eq!(s.min_active, u64::from(rate).div_ceil(1000));
        assert_eq!(s.hold, (3 * u64::from(rate)).div_ceil(1000));
        assert_eq!(s.pre_roll, u64::from(rate).div_ceil(50));
        assert_eq!(s.tail, u64::from(rate).div_ceil(4));
        let mut whole = EdgeAnalyzer::new(rate, 2, s).unwrap();
        whole.push_interleaved(&input).unwrap();
        let expected = whole.finish().unwrap();
        assert_eq!(expected.signal_end, Some(28207));
        for n in [1, 7, 64, 257, 1024, 4096, 8192, 16384, 17001] {
            let mut m = EdgeAnalyzer::new(rate, 2, s).unwrap();
            for (i, start) in (0..left.len()).step_by(n).enumerate() {
                let end = (start + n).min(left.len());
                if i % 2 == 0 {
                    m.push_interleaved(&input[2 * start..2 * end]).unwrap();
                } else {
                    m.push_planar(&[&left[start..end], &right[start..end]])
                        .unwrap();
                }
            }
            assert_eq!(m.finish().unwrap(), expected);
        }
    }
}

#[test]
fn malformed_blocks_are_rejected_before_any_state_change() {
    for (rate, channels, error) in [
        (7999, 1, InvalidRate),
        (384001, 2, InvalidRate),
        (48000, 0, InvalidChannelCount),
        (48000, 65, InvalidChannelCount),
    ] {
        assert_eq!(
            EdgeAnalyzer::new(rate, channels, EdgeSettings::default()).err(),
            Some(EdgeError::Input(error))
        );
    }
    let create = |s| EdgeAnalyzer::new(48000, 2, s);
    for threshold_dbfs in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.0,
        -0.0,
        0.5,
        -320.01,
    ] {
        assert_eq!(
            create(EdgeSettings {
                threshold_dbfs,
                ..Default::default()
            })
            .err(),
            Some(EdgeError::InvalidThreshold)
        );
    }
    assert_eq!(
        create(EdgeSettings {
            min_active: 0,
            ..Default::default()
        })
        .err(),
        Some(EdgeError::InvalidMinimum)
    );
    let mut m = create(EdgeSettings::default()).unwrap();
    m.push_silence(17).unwrap();
    m.push_interleaved(&[]).unwrap();
    m.push_planar(&[&[], &[]]).unwrap();
    assert_eq!(m.push_planar(&[]), Err(EdgeError::Input(BlockShape)));
    assert_eq!(
        m.push_planar(&[&[], &[0.0]]),
        Err(EdgeError::Input(BlockShape))
    );
    assert_eq!(
        m.push_interleaved(&[0.0]),
        Err(EdgeError::Input(BlockShape))
    );
    for broken in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        let error = Err(EdgeError::Input(NonFiniteSample {
            frame: 18,
            channel: 1,
        }));
        assert_eq!(m.push_interleaved(&[1.0, 2.0, 3.0, broken]), error);
        assert_eq!(m.push_planar(&[&[1.0, 3.0], &[2.0, broken]]), error);
    }
    m.push_interleaved(&[0.0, 0.2]).unwrap();
    let r = m.finish().unwrap();
    assert_eq!(
        (r.frames, r.above_threshold_frames, r.signal_start),
        (18, 1, Some(17))
    );
}

#[test]
fn largest_positions_padding_and_retained_tail_are_checked_in_frames() {
    let mut m = EdgeAnalyzer::new(
        8000,
        1,
        EdgeSettings {
            pre_roll: u64::MAX,
            tail: u64::MAX,
            hold: u64::MAX,
            min_active: 2,
            ..Default::default()
        },
    )
    .unwrap();
    m.push_interleaved(&[1.0]).unwrap();
    m.push_silence(u64::MAX - 2).unwrap();
    m.push_interleaved(&[-1.0]).unwrap();
    let overflow = Err(EdgeError::Input(FrameOverflow));
    assert_eq!(m.push_silence(1), overflow);
    assert_eq!(m.push_planar(&[&[0.0]]), overflow);
    let r = m.finish().unwrap();
    assert_eq!(r.signal_end, Some(u64::MAX));
    let p = r.plan.unwrap();
    assert_eq!(p.kept_frames, u64::MAX);
    assert_eq!(p.output_frames, u64::MAX);
    assert_eq!(p.tail_missing, u64::MAX);

    let settings = EdgeSettings {
        pad_before: u64::MAX,
        pad_after: 1,
        ..Default::default()
    };
    assert_eq!(
        EdgeAnalyzer::new(8000, 1, settings).err(),
        Some(EdgeError::OutputOverflow)
    );
    let mut m = EdgeAnalyzer::new(
        8000,
        1,
        EdgeSettings {
            pad_after: 0,
            ..settings
        },
    )
    .unwrap();
    m.push_interleaved(&[0.25]).unwrap();
    assert_eq!(m.finish(), Err(EdgeError::OutputOverflow));
}

#[test]
fn synthetic_decay_keeps_actual_pcm_and_reports_unavailable_tail() {
    let mut pcm = vec![0.0; 48000];
    let onset = 3000;
    for (i, value) in pcm[onset..].iter_mut().enumerate() {
        let db = -20.0 - 100.0 * i as f64 / 48000.0;
        *value = (10.0_f64.powf(db / 20.0) * if i % 2 == 0 { 1.0 } else { -1.0 }) as f32;
    }
    let settings = EdgeSettings::voice(48000);
    let r = analyze(1, settings, &pcm);
    assert_eq!(r.signal_start, Some(3000));
    assert_eq!(r.signal_end, Some(22200));
    let p = r.plan.unwrap();
    assert_eq!((p.source_start, p.source_end), (2040, 34200));
    assert_eq!((p.tail_kept, p.tail_missing), (12000, 0));
    assert!(pcm[p.source_end as usize - 1].abs() > 0.0);

    let shortened = analyze(
        1,
        EdgeSettings {
            pad_after: 12000,
            ..settings
        },
        &pcm[..24000],
    );
    let p = shortened.plan.unwrap();
    assert_eq!((p.tail_kept, p.tail_missing), (1800, 10200));
    assert_eq!((p.source_end, p.output_frames), (24000, 33960));
    assert_eq!(shortened.signal_end, r.signal_end);
}

#[test]
fn state_is_constant_even_for_long_silent_gaps() {
    let tone = [0.25; 4096];
    let operations = realtime::measure(|| {
        let mut m = EdgeAnalyzer::new(48000, 2, EdgeSettings::voice(48000)).unwrap();
        m.push_interleaved(&tone).unwrap();
        m.push_silence(10_000_000_000).unwrap();
        m.push_planar(&[&tone, &tone]).unwrap();
        let r = m.finish().unwrap();
        assert_eq!(r.plan.unwrap().kept_frames, 10_000_006_144);
    });
    assert_eq!(operations, 0);
}
