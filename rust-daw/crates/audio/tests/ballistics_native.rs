// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional METER-01 differential test. Compile the actual Ardour DSP and
//! the scalar peak path in an isolated, temporary offline driver.
use daw_lab_audio::ballistics::{MeterBank, MeterKind::*, MeterSettings, MidiActivity};
use std::f64::consts::TAU;
use std::fs;
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn section<'a>(s: &'a str, begin: &str, end: &str) -> &'a str {
    let source = &s[s.find(begin).expect("Ardour reference start changed")..];
    &source[..source.find(end).expect("Ardour reference end changed")]
}

fn compile(exe: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../libs/ardour");
    let source = |file: &str| fs::read_to_string(root.join(file)).unwrap();
    let meter = source("meter.cc");
    // Use the original C++ bodies verbatim. Keep only the dependencies
    // necessary for one audio channel and one MIDI port, with no session.
    let driver = DRIVER
        .replace(
            "/*MAX*/",
            section(
                &source("ardour/utils.h"),
                "static inline float f_max(",
                "\n}",
            ),
        )
        .replace(
            "/*PEAK*/",
            section(&source("mix.cc"), "float\ndefault_compute_peak (", "\n}"),
        )
        .replace(
            "/*CLOCK*/",
            section(&meter, "const uint32_t zoh ", "/* Meter MIDI */"),
        )
        .replace(
            "/*MIDI*/",
            section(&meter, "/* Meter MIDI */", "/* Audio Meters */"),
        )
        .replace(
            "/*EVENT*/",
            section(
                &source("../evoral/evoral/Event.h"),
                "uint8_t  type()",
                "bool     is_note_off()",
            ),
        )
        .replace(
            "/*DPM*/",
            section(
                &meter,
                "if (bufs.get_audio (i).silent ())",
                "if (_meter_type & (MeterKrms",
            ),
        )
        .replace(
            "/*END*/",
            section(&meter, "if (_bufcnt > zoh) {\n\t\t_bufcnt = 0;", "\n}"),
        );

    let mut compiler = Command::new("c++")
        .current_dir(root)
        .args([
            "-std=c++17",
            "-O2",
            "-fno-fast-math",
            "-ffp-contract=off",
            "-I.",
            "-I../pbd",
            "-I../evoral",
            "kmeterdsp.cc",
            "vumeterdsp.cc",
            "iec1ppmdsp.cc",
            "iec2ppmdsp.cc",
            "-x",
            "c++",
            "-",
            "-o",
        ])
        .arg(exe)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    compiler
        .stdin
        .take()
        .unwrap()
        .write_all(driver.as_bytes())
        .unwrap();
    assert!(compiler.wait().unwrap().success());
}

const DRIVER: &str = r#"
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include "ardour/dB.h"
#include "ardour/kmeterdsp.h"
#include "ardour/vumeterdsp.h"
#include "ardour/iec1ppmdsp.h"
#include "ardour/iec2ppmdsp.h"
#include "evoral/midi_events.h"
namespace ARDOUR { using Sample = float; }
using pframes_t = uint32_t;
using std::max;
/*MAX*/
}
/*PEAK*/
}
auto compute_peak = default_compute_peak;
struct Params {
    uint32_t fs;
    float fall;
    int64_t nominal_sample_rate() const { return fs; }
    float get_meter_falloff() const { return fall; }
};
using samplepos_t = int64_t;
namespace Evoral {
template<class T> struct Event {
    const uint8_t* _buf;
    Event(const uint8_t* buf, bool) : _buf(buf) {}
    const uint8_t* buffer() const { return _buf; }
    /*EVENT*/
};
}
struct MidiBuffer {
    using const_iterator = const uint8_t (*)[3];
    uint8_t messages[3][3];
    uint8_t used;
    const_iterator begin() const { return messages; }
    const_iterator end() const { return messages + used; }
    size_t capacity() const { return 256; }
};
struct Input {
    float x[4096];
    MidiBuffer midi;
    const MidiBuffer& get_midi(int) const { return midi; }
    bool is_silent;
    const Input& get_audio(int) const { return *this; }
    const float* data() const { return x; }
    bool silent() const { return is_silent; }
};
int main() {
    Input bufs;
    Params _session;
    if (fread(&_session.fs, sizeof(uint32_t), 1, stdin) != 1 ||
        fread(&_session.fall, sizeof(float), 1, stdin) != 1) return 1;
    const auto* Config = &_session;
    const auto fs = _session.fs;
    Kmeterdsp::init(fs); Vumeterdsp::init(fs);
    Iec1ppmdsp::init(fs); Iec2ppmdsp::init(fs);
    Kmeterdsp k; Vumeterdsp vu; Iec1ppmdsp iec1; Iec2ppmdsp iec2;
    const uint32_t i = 0, n_midi = 1;
    const bool reset_dpm = false, reset_max = false;
    const float silent = -std::numeric_limits<float>::infinity();
    float _peak_buffer[2] = {0}, _peak_power[2] = {0, silent}, _max_peak_signal[2] = {0};
    uint32_t _bufcnt = 0, nframes, flags;
    uint64_t count = 0;
    double sum = 0;
    float peak = 0;
    while (fread(&nframes, sizeof(uint32_t), 1, stdin) == 1) {
        if (nframes > 4096 || nframes == 0 ||
            fread(&flags, sizeof(uint32_t), 1, stdin) != 1 ||
            fread(bufs.x, sizeof(float), nframes, stdin) != nframes) return 2;
        bufs.is_silent = flags & 1;
        if (fread(&bufs.midi.used, 1, 1, stdin) != 1 || bufs.midi.used > 3 ||
            fread(bufs.midi.messages, 3, bufs.midi.used, stdin) != bufs.midi.used) return 4;
        uint32_t n = 0;
        if (flags & 4) {
            k.reset(); vu.reset(); iec1.reset(); iec2.reset();
            _bufcnt = 0; _peak_buffer[1] = _max_peak_signal[1] = 0;
            _peak_power[0] = 0; _peak_power[1] = silent;
            count = 0; sum = 0; peak = 0;
        }
        /*CLOCK*/
        /*MIDI*/
        /*DPM*/
        /*END*/
        k.process(bufs.x, nframes); vu.process(bufs.x, nframes);
        iec1.process(bufs.x, nframes); iec2.process(bufs.x, nframes);
        for (uint32_t j = 0; j < nframes; ++j) {
            const double x = bufs.x[j];
            sum += x * x;
            peak = max(peak, fabsf(bufs.x[j]));
        }
        count += nframes;
        if (flags & 2) {
            float values[] = {
                peak, float(std::sqrt(sum / count)), _max_peak_signal[n], _peak_power[n],
                accurate_coefficient_to_dB(k.read()), accurate_coefficient_to_dB(vu.read()),
                accurate_coefficient_to_dB(iec1.read()), accurate_coefficient_to_dB(iec2.read()),
                _peak_power[0]
            };
            if (fwrite(values, sizeof(float), 9, stdout) != 9) return 3;
            count = 0; sum = 0; peak = 0;
        }
    }
    return ferror(stdin) ? 4 : 0;
}
"#;

fn compare(exe: &Path, rate: u32, frames: usize, falloff: u16, deltas: &mut [f32; 9]) -> usize {
    let mut file = tempfile::tempfile().unwrap();
    let mut input = BufWriter::new(&mut file);
    input.write_all(&rate.to_ne_bytes()).unwrap();
    input
        .write_all(&(f32::from(falloff) / 10.0).to_ne_bytes())
        .unwrap();
    let mut meters = [K14, Vu, Din, Bbc].map(|kind| {
        MeterBank::new(
            rate,
            1,
            MeterSettings {
                kind,
                hold_ms: 0,
                falloff_tenths: falloff,
            },
        )
        .unwrap()
    });
    let mut samples = vec![0.0; frames];
    let mut midi = MidiActivity::new(rate, falloff).unwrap();
    let mut readings = Vec::new();
    let mut offset = 0;
    for (stage, ms) in [100, 550, 350, 50, 350, 50, 400, 500]
        .into_iter()
        .enumerate()
    {
        let count = (rate as usize * ms).div_ceil(frames * 1000);
        for j in 0..count {
            let mute = matches!(stage, 0 | 2 | 5);
            let reset = stage == 5 && j == 0;
            let read = j % [1, 2, 7][stage % 3] == 0 || j == count - 1;
            for (index, sample) in samples.iter_mut().enumerate() {
                let t = TAU * (offset + index) as f64 / f64::from(rate);
                *sample = match stage {
                    1 => 0.1 * (1000.0 * t).sin(),
                    3 if j == 0 && index == frames - 1 => -1.25,
                    4 => 0.9 * (9983.0 * t).sin(),
                    6 => 0.82 * (149.0 * t).sin() - 0.67 * (5119.0 * t).cos(),
                    _ => 0.0,
                } as f32;
            }
            offset += frames;
            let flags = u32::from(mute) | (u32::from(read) << 1) | (u32::from(reset) << 2);
            input.write_all(&(frames as u32).to_ne_bytes()).unwrap();
            input.write_all(&flags.to_ne_bytes()).unwrap();
            for x in &samples {
                input.write_all(&x.to_ne_bytes()).unwrap();
            }
            let events: &[&[u8]] = match (stage, j % 59) {
                (1, 0) => &[&[0x90, 60, 33], &[0x9a, 72, 81], &[0xb0, 7, 42]],
                (3, 0) => &[&[0x9f, 60, 127]],
                (4, 0..=2) => &[&[0xb3, 1, 84], &[0x81, 60, 0]],
                (6, 0) => &[&[0x90, 60, 0], &[0x82, 60, 99]],
                _ => &[],
            };
            input.write_all(&[events.len() as u8]).unwrap();
            for event in events {
                input.write_all(event).unwrap();
            }
            if reset {
                midi.reset();
            }
            midi.process(frames, 256, events).unwrap();
            for bank in &mut meters {
                if reset {
                    bank.reset();
                }
                if mute {
                    bank.process_silence(frames).unwrap();
                } else {
                    bank.process_interleaved(&samples).unwrap();
                }
            }
            if read {
                let [k, vu, din, bbc] = meters.each_mut().map(|m| m.read(0).unwrap());
                let level = |v: Option<f32>| v.unwrap_or(f32::NEG_INFINITY);
                readings.push([
                    k.sample_peak,
                    k.rms,
                    k.max_sample_peak,
                    level(k.peak_dbfs),
                    level(k.level_dbfs),
                    level(vu.level_dbfs),
                    level(din.level_dbfs),
                    level(bbc.level_dbfs),
                    midi.read(),
                ]);
            }
        }
    }
    input.flush().unwrap();
    drop(input);
    file.rewind().unwrap();
    let response = Command::new(exe).stdin(file).output().unwrap();
    assert!(response.status.success());
    assert_eq!(response.stdout.len(), readings.len() * 36);
    let mut bytes = response
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_ne_bytes(*b));
    for (tick, actual) in readings.iter().enumerate() {
        for (i, &got) in actual.iter().enumerate() {
            let mut reference = bytes.next().unwrap();
            if i >= 3 && reference < -120.0 {
                reference = f32::NEG_INFINITY;
            }
            if got == reference {
                continue;
            }
            let delta = (got - reference).abs();
            let limit = [
                0.0, 1e-7, 2e-6, 0.0001, 0.00001, 0.00001, 0.00001, 0.00001, 1e-7,
            ][i];
            assert!(
                delta <= limit,
                "{rate} Hz, {frames} frames, tick {tick}, field {i}, Rust {got}, C++ {reference}"
            );
            deltas[i] = deltas[i].max(delta);
        }
    }
    readings.len()
}

#[test]
#[ignore = "requires a C++17 compiler and the Ardour sources in this checkout"]
fn every_display_tick_matches_ardour_dsp() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("ballistics-native");
    compile(&exe);
    let mut deltas = [0.0_f32; 9];
    let mut count = 0;
    for rate in [44100, 48000, 96000, 192000] {
        for (frames, falloff) in [64, 128, 256, 512, 1024, 2048, 4096]
            .into_iter()
            .zip([66, 86, 120, 133, 200, 320, 133])
        {
            count += compare(&exe, rate, frames, falloff, &mut deltas);
        }
    }
    println!(
        "{count} reads. Max errors for raw peak, RMS, native maximum, DPM, K, VU, IEC I, IEC II and MIDI: {deltas:?}"
    );
}
