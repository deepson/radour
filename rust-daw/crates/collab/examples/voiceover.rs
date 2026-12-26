// SPDX-License-Identifier: GPL-3.0-or-later
//! Two in-memory peers. No devices, threads, files or wall clock.
use daw_collab::*;

fn main() {
    let project = Project {
        id: ProjectId(17),
        sample_rate: 48_000.try_into().unwrap(),
    };
    let voice = ActorId(1);
    let editor = ActorId(2);
    let mut a = Replica::new(project, voice);
    let mut b = Replica::new(project, editor);
    let mut speaker = Presence::new(project, voice);
    let mut listener = Presence::new(project, editor);
    let stream = MonitorStream(7);

    let mut local = Playback {
        frame: 17,
        playing: false,
    };
    let lead = Playback {
        frame: 96_000,
        playing: true,
    };
    let offer = speaker.publish(120, lead, Some(stream)).unwrap();
    assert_eq!(listener.receive(offer), Ok(None));
    println!(
        "Мой транспорт — {}. У диктора — {}.",
        local.frame, lead.frame
    );
    local = listener.follow(Some(voice)).unwrap().unwrap();
    assert_eq!(local, lead);
    listener.select_mic(Some(voice)).unwrap();
    listener.start_monitor(0, 4, 1).unwrap();

    // A synthetic mono take. Preview block 1 arrives before 0, block 2 is lost.
    let original = [
        0.0, -0.0, 0.1, -0.2, 0.3, 0.4, -0.5, 0.1, 0.25, 0.5, -0.25, 0.0, -0.1, 0.2, 0.1, -0.0,
    ];
    let channels = 1.try_into().unwrap();
    let mut preview = [0.0; 16];
    let packet = |i: usize| MicBlock {
        project,
        input: MicInput {
            peer: voice,
            stream,
        },
        number: i as u64,
        samples: &original[4 * i..4 * i + 4],
    };
    listener.push_mic(packet(1)).unwrap();
    assert_eq!(listener.read_mic(&mut [0.0; 4]), Ok(Playout::Priming));
    listener.push_mic(packet(0)).unwrap();
    listener.push_mic(packet(3)).unwrap();
    for (n, out) in preview.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let status = listener.read_mic(out).unwrap();
        println!("Прослушивание — {status:?}");
        if n == 2 {
            assert_eq!(status, Playout::Gap(2));
            assert_eq!(*out, [0.0; 4]);
        } else {
            assert_eq!(status, Playout::Audio(n as u64));
            assert_eq!(
                out.map(f32::to_bits),
                original.as_chunks::<4>().0[n].map(f32::to_bits)
            );
        }
    }

    let source = OriginalPcm::from_interleaved(project.sample_rate, channels, &original).unwrap();
    let take = a.create(Change::Source(source)).unwrap();
    let id = take.target;
    b.apply(take).unwrap();
    listener.disconnect(voice);
    assert_eq!(listener.mic(), None);
    a.edit(id, Change::GainDb(-1)).unwrap();
    let chosen = b.edit(id, Change::GainDb(-3)).unwrap();
    let name = a.edit(id, Change::Label("Ника · дубль 2".into())).unwrap();
    b.apply(name.clone()).unwrap();
    assert_eq!(b.apply(name), Ok(Applied::Duplicate));
    let delta = a.reconcile(&mut b).unwrap();
    assert_eq!(
        delta,
        Exchange {
            received: 1,
            sent: 1
        }
    );
    assert_eq!(b.history().count(), 4);
    assert!(a.history().eq(b.history()));
    assert_eq!(a.get(id, Field::Gain), Some(&chosen));
    assert_eq!(a.reconcile(&mut b), Ok(Exchange::default()));
    println!(
        "После обрыва — {delta:?}. В журнале {} правки. Уровень −3 дБ.",
        b.history().count()
    );

    let back = speaker.publish(300, Playback::default(), None).unwrap();
    assert_eq!(listener.receive(back), Ok(None));
    assert_eq!(listener.mic(), None);
    let expected = b.source(id).unwrap();
    assert_eq!(
        expected
            .verify(project.sample_rate, channels, &preview)
            .unwrap_err(),
        PcmError::Hash
    );
    let transfer = original;
    let verified = expected
        .verify(project.sample_rate, channels, &transfer)
        .unwrap();
    assert!(
        verified
            .samples()
            .iter()
            .zip(original)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
    println!(
        "Оригинал совпал побитово. BLAKE3 {}",
        blake3::Hash::from(verified.source().blake3)
    );
}
