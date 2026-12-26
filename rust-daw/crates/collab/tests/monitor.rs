// SPDX-License-Identifier: GPL-3.0-or-later
use daw_collab::*;

const VOICE: ActorId = ActorId(1);
const INPUT: MicInput = MicInput {
    peer: VOICE,
    stream: MonitorStream(9),
};

fn project() -> Project {
    Project {
        id: ProjectId(7),
        sample_rate: 48_000.try_into().unwrap(),
    }
}

fn pair() -> (Presence, Presence) {
    let mut voice = Presence::new(project(), VOICE);
    let mut editor = Presence::new(project(), ActorId(2));
    let offer = voice
        .publish(0, Playback::default(), Some(INPUT.stream))
        .unwrap();
    editor.receive(offer).unwrap();
    assert_eq!(editor.start_monitor(0, 4, 1), Err(MonitorError::Inactive));
    editor.select_mic(Some(VOICE)).unwrap();
    (voice, editor)
}

fn block(number: u64, samples: &[f32]) -> MicBlock<'_> {
    MicBlock {
        project: project(),
        input: INPUT,
        number,
        samples,
    }
}

#[test]
fn reordered_preview_is_bit_exact_across_wraps_and_gaps() {
    let (_, mut listener) = pair();
    listener.start_monitor(0, 4, 2).unwrap();
    let mut out = [1.0; 4];
    // Reverse each group of four, drop one packet in five. The reference
    // timeline depends only on block numbers, never on the ring indices.
    let samples = |n: u64| [n as f32 / 128.0, -0.0, f32::from_bits(1), -0.125];
    for base in (0..128).step_by(4) {
        for n in (base..base + 4).rev() {
            if n % 5 == 3 {
                continue;
            }
            let data = samples(n);
            assert_eq!(listener.push_mic(block(n, &data)), Ok(Arrival::Buffered));
            assert_eq!(listener.push_mic(block(n, &data)), Ok(Arrival::Duplicate));
            if n == 2 || n == 1 {
                assert_eq!(listener.read_mic(&mut out), Ok(Playout::Priming));
                assert_eq!(out.map(f32::to_bits), [0; 4]);
            }
        }
        for n in base..base + 4 {
            if n % 5 == 3 {
                assert_eq!(listener.read_mic(&mut out), Ok(Playout::Gap(n)));
                assert_eq!(out.map(f32::to_bits), [0; 4]);
            } else {
                assert_eq!(listener.read_mic(&mut out), Ok(Playout::Audio(n)));
                assert_eq!(out.map(f32::to_bits), samples(n).map(f32::to_bits));
            }
            assert_eq!(
                listener.push_mic(block(n, &samples(n))),
                Err(MonitorError::Late)
            );
        }
    }
}

#[test]
fn invalid_packets_and_buffer_sizes_cannot_displace_pending_audio() {
    let (_, mut listener) = pair();
    use MonitorError::*;
    assert_eq!(listener.start_monitor(0, 0, 0), Err(BlockSize));
    assert_eq!(listener.start_monitor(0, 2049, 0), Err(BlockSize));
    assert_eq!(listener.start_monitor(0, 1, 32), Err(Delay));
    listener.start_monitor(10, 1, 0).unwrap();
    let packet = block(10, &[-0.0]);
    let mut foreign = packet;
    foreign.project.sample_rate = 44_100.try_into().unwrap();
    assert_eq!(listener.push_mic(foreign), Err(WrongProject));
    for input in [
        MicInput {
            peer: ActorId(3),
            ..INPUT
        },
        MicInput {
            stream: MonitorStream(8),
            ..INPUT
        },
    ] {
        assert_eq!(
            listener.push_mic(MicBlock { input, ..packet }),
            Err(WrongInput)
        );
    }
    assert_eq!(listener.push_mic(block(10, &[f32::NAN])), Err(NonFinite));
    assert_eq!(listener.push_mic(block(10, &[])), Err(BlockSize));
    listener.push_mic(packet).unwrap();
    assert_eq!(listener.push_mic(block(10, &[0.0])), Err(ConflictingBlock));
    assert_eq!(listener.push_mic(block(42, &[1.0])), Err(OutsideWindow));
    listener.push_mic(block(41, &[0.5])).unwrap();
    let mut wrong = [1.0; 2];
    assert_eq!(listener.read_mic(&mut wrong), Err(BlockSize));
    assert_eq!(wrong, [0.0; 2]);
    let mut out = [1.0];
    assert_eq!(listener.read_mic(&mut out), Ok(Playout::Audio(10)));
    assert_eq!(out[0].to_bits(), (-0.0_f32).to_bits());
    listener.push_mic(block(42, &[1.0])).unwrap();
    for n in 11..41 {
        assert_eq!(listener.read_mic(&mut out), Ok(Playout::Gap(n)));
    }
    assert_eq!(listener.read_mic(&mut out), Ok(Playout::Audio(41)));
    assert_eq!(out, [0.5]);
    assert_eq!(listener.read_mic(&mut out), Ok(Playout::Audio(42)));
    assert_eq!(out, [1.0]);

    listener.start_monitor(u64::MAX, 1, 0).unwrap();
    listener.push_mic(block(u64::MAX, &[0.5])).unwrap();
    assert_eq!(listener.read_mic(&mut out), Ok(Playout::Audio(u64::MAX)));
    assert_eq!(listener.read_mic(&mut out), Err(Exhausted));
    assert_eq!(out, [0.0]);
    assert_eq!(listener.push_mic(packet), Err(Exhausted));
}

#[test]
fn revocation_and_disconnect_drop_queued_samples_even_after_reselection() {
    for event in 0..4 {
        let (mut voice, mut editor) = pair();
        editor.start_monitor(0, 1, 0).unwrap();
        editor.push_mic(block(0, &[0.8])).unwrap();
        match event {
            0 => editor.disconnect(VOICE),
            1 => editor.select_mic(None).unwrap(),
            _ => {
                let stream = (event == 2).then_some(MonitorStream(10));
                editor
                    .receive(voice.publish(5, Playback::default(), stream).unwrap())
                    .unwrap();
            }
        }
        assert_eq!(editor.mic(), None);
        let mut out = [1.0];
        assert_eq!(editor.read_mic(&mut out), Err(MonitorError::Inactive));
        assert_eq!(out, [0.0]);
        editor
            .receive(
                voice
                    .publish(5, Playback::default(), Some(INPUT.stream))
                    .unwrap(),
            )
            .unwrap();
        editor.select_mic(Some(VOICE)).unwrap();
        assert_eq!(editor.read_mic(&mut out), Err(MonitorError::Inactive));
        editor.start_monitor(1, 1, 0).unwrap();
        assert_eq!(editor.push_mic(block(0, &[0.8])), Err(MonitorError::Late));
        assert_eq!(editor.read_mic(&mut out), Ok(Playout::Gap(1)));
        assert_eq!(out, [0.0]);
    }
}

#[test]
fn local_recording_cancels_follow_but_keeps_the_chosen_monitor() {
    let (mut voice, mut editor) = pair();
    let offer = *editor.peer(VOICE).unwrap();
    editor.follow(Some(VOICE)).unwrap();
    editor.start_monitor(0, 1, 0).unwrap();
    editor.push_mic(block(0, &[0.25])).unwrap();
    editor.set_recording(true);
    let next = voice
        .publish(
            6,
            Playback {
                frame: 123,
                playing: true,
            },
            Some(INPUT.stream),
        )
        .unwrap();
    assert_eq!(editor.receive(next), Ok(None));
    assert_eq!(editor.follow(Some(VOICE)), Err(Error::Recording));
    let mut out = [0.0];
    assert_eq!(editor.read_mic(&mut out), Ok(Playout::Audio(0)));
    assert_eq!(out, [0.25]);

    editor.push_mic(block(1, &[0.5])).unwrap();
    editor.disconnect(VOICE);
    assert_eq!(editor.receive(offer), Ok(None));
    assert_eq!(editor.select_mic(Some(VOICE)), Err(Error::UnknownPeer));
    assert_eq!(editor.read_mic(&mut out), Err(MonitorError::Inactive));
    assert_eq!(out, [0.0]);
    editor.set_recording(false);
    let back = voice
        .publish(7, Playback::default(), Some(MonitorStream(10)))
        .unwrap();
    assert_eq!(editor.receive(back), Ok(None));
    assert_eq!(editor.mic(), None);
    editor.select_mic(Some(VOICE)).unwrap();
    editor.start_monitor(0, 1, 0).unwrap();
    assert_eq!(
        editor.push_mic(block(1, &[0.5])),
        Err(MonitorError::WrongInput)
    );
}
