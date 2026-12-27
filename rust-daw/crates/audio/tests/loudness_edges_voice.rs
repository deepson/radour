// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::loudness::edges::{EdgeAnalyzer, EdgeReport, EdgeSettings, EdgeStatus};

#[path = "support/loudness_edges_signal.rs"]
mod signal;

fn measure(rate: u32, pcm: &[f32], settings: EdgeSettings, size: usize) -> EdgeReport {
    let mut m = EdgeAnalyzer::new(rate, 1, settings).unwrap();
    for block in pcm.chunks(size) {
        m.push_interleaved(block).unwrap();
    }
    m.finish().unwrap()
}

#[test]
fn voice_can_miss_weak_openings_and_endings_even_with_the_requested_tail() {
    for rate in [8000, 44100, 48000, 96000, 384000] {
        let ms = |time: u64| u64::from(rate) * time / 1000;
        let pcm = signal::bursts(rate, -52.0);
        let voice = EdgeSettings::voice(rate);
        let sensitive = EdgeSettings {
            threshold_dbfs: -76.0,
            ..voice
        };
        let all_quiet = signal::bursts(rate, -68.0);
        let stock = measure(rate, &pcm, voice, 257);
        let lowered = measure(rate, &pcm, sensitive, 257);
        let quiet = measure(rate, &all_quiet, voice, 257);
        let recovered = measure(rate, &all_quiet, sensitive, 257);
        let raw = measure(rate, &all_quiet, EdgeSettings::default(), 257);
        assert_eq!(quiet.status, EdgeStatus::Silence);
        assert!(quiet.plan.is_none());
        assert_eq!(recovered.status, EdgeStatus::Signal);
        assert_eq!(raw.status, EdgeStatus::Signal);
        assert_eq!(recovered.signal_start, lowered.signal_start);
        assert_eq!(recovered.signal_end, lowered.signal_end);
        assert!(raw.signal_start <= lowered.signal_start);
        assert!(raw.signal_end >= lowered.signal_end);
        assert!((ms(425)..ms(436)).contains(&stock.signal_start.unwrap()));
        assert!((ms(464)..=ms(475)).contains(&stock.signal_end.unwrap()));
        let p = stock.plan.unwrap();
        assert!(p.source_start > ms(260) && p.source_end < ms(740));
        assert_eq!(p.tail_missing, 0);
        assert!((ms(120)..ms(131)).contains(&lowered.signal_start.unwrap()));
        assert!((ms(869)..=ms(880)).contains(&lowered.signal_end.unwrap()));
        let full = lowered.plan.unwrap();
        assert!(full.source_start <= ms(120));
        assert_eq!(full.source_end, u64::from(rate));
        assert!(full.tail_missing > 0);
        let retained = &pcm[full.source_start as usize..full.source_end as usize];
        let gap = |t| (ms(t) - full.source_start) as usize;
        assert!(retained[gap(260)..gap(425)].iter().all(|&x| x == 0.0));
        assert!(retained[gap(799)..gap(823)].iter().all(|&x| x == 0.0));
        for n in [1, 64, 4096, pcm.len()] {
            assert_eq!(measure(rate, &pcm, voice, n), stock);
            assert_eq!(measure(rate, &pcm, sensitive, n), lowered);
        }
        println!(
            "{rate} Hz, voice [{}..{}) keep [{}..{}), -76 [{}..{}) keep [{}..{}), missing {}",
            stock.signal_start.unwrap(),
            stock.signal_end.unwrap(),
            p.source_start,
            p.source_end,
            lowered.signal_start.unwrap(),
            lowered.signal_end.unwrap(),
            full.source_start,
            full.source_end,
            full.tail_missing
        );
    }
}

#[test]
fn a_gap_at_the_hold_limit_does_not_contribute_active_frames() {
    let voice = EdgeSettings::voice(48000);
    let half = voice.min_active as usize / 2;
    let active = vec![0.5; half];
    let quiet = vec![0.0; half];
    for gap in [0, 1, voice.hold - 1, voice.hold, voice.hold + 1, 96000] {
        let mut m = EdgeAnalyzer::new(48000, 2, voice).unwrap();
        m.push_silence(127).unwrap();
        m.push_planar(&[&active, &quiet]).unwrap();
        m.push_silence(gap).unwrap();
        m.push_planar(&[&quiet, &active]).unwrap();
        let r = m.finish().unwrap();
        assert_eq!(r.above_threshold_frames, voice.min_active);
        if gap <= voice.hold {
            assert_eq!(r.signal_start, Some(127));
            assert_eq!(r.signal_end, Some(127 + gap + voice.min_active));
            assert_eq!(r.plan.unwrap().pre_roll_kept, 127);
        } else {
            assert_eq!(r.status, EdgeStatus::Unconfirmed);
            assert_eq!(r.ignored_active_frames, voice.min_active);
        }
    }
}

#[test]
fn sparse_clicks_are_rejected_but_a_dense_train_can_pass() {
    let voice = EdgeSettings::voice(48000);
    for gap in [voice.hold, voice.hold + 1] {
        let mut m = EdgeAnalyzer::new(48000, 1, voice).unwrap();
        for _ in 0..voice.min_active {
            m.push_silence(gap).unwrap();
            m.push_interleaved(&[1.0]).unwrap();
        }
        let r = m.finish().unwrap();
        assert_eq!(r.above_threshold_frames, 48);
        if gap == voice.hold {
            assert_eq!(r.status, EdgeStatus::Signal);
            assert_eq!(r.signal_start, Some(gap));
            assert_eq!(r.signal_end, Some((gap + 1) * voice.min_active));
        } else {
            assert_eq!(r.status, EdgeStatus::Unconfirmed);
            assert!(r.plan.is_none());
        }
    }
}
