// SPDX-License-Identifier: GPL-3.0-or-later
//! Independent, optional comparisons using code compiled directly from
//! this checkout. Only synthetic Float32 PCM is passed to the reference.
use daw_lab_audio::spectrum::{
    RTA_STEP, Rta, RtaSpeed, RtaWarp, SELECTION_BINS, SELECTION_SIZE, SelectionFft,
};
use std::f64::consts::TAU;
use std::fs;
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn section<'a>(s: &'a str, begin: &str, end: &str) -> &'a str {
    let source = &s[s.find(begin).expect("reference start changed")..];
    &source[..source.find(end).expect("reference end changed")]
}

fn compile(exe: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let source = |file: &str| fs::read_to_string(root.join(file)).unwrap();
    let dsp = source("libs/ardour/ardour/dsp_filter.h");
    let gtk = source("rust-daw/crates/audio/tests/ardour-reference/fft_result.cc");
    // Omit GUI plumbing and JSON serialization. Use the actual planner
    // options, windows, power calculations, quantizer and perceptual filter.
    let driver = DRIVER
        .replace(
            "/*SELECTION*/",
            section(
                &source("tools/lab/engine/fft.inc.h"),
                "struct SelectionFFT {",
                "Json finish (",
            ),
        )
        .replace(
            "/*GRAPH*/",
            section(
                &source("rust-daw/crates/audio/tests/ardour-reference/fft_graph.cc"),
                "// Hanning window",
                "_logScale =",
            ),
        )
        .replace(
            "/*RESULT*/",
            section(
                &source("rust-daw/crates/audio/tests/ardour-reference/fft_result.h"),
                "class FFTResult\n",
                "#endif",
            ),
        )
        .replace(
            "/*ANALYZE*/",
            &gtk[gtk.find("FFTResult::FFTResult(").unwrap()..],
        )
        .replace(
            "/*BASE*/",
            section(
                &dsp,
                "class LIBARDOUR_API SpectrumAnalyzer",
                "class LIBARDOUR_API FFTSpectrum",
            ),
        )
        .replace(
            "/*RTA*/",
            section(
                &dsp,
                "class LIBARDOUR_API PerceptualAnalyzer",
                "class LIBARDOUR_API StereoCorrelation",
            ),
        )
        .replace(
            "/*FILTER*/",
            section(
                &source("libs/ardour/dsp_filter.cc"),
                "PerceptualAnalyzer::Trace::Trace",
                "StereoCorrelation::StereoCorrelation",
            ),
        );
    let mut compiler = Command::new("c++")
        .args([
            "-std=c++17",
            "-O2",
            "-fno-fast-math",
            "-ffp-contract=off",
            "-x",
            "c++",
            "-",
            "-lfftw3f",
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
#include <cassert>
#include <cfloat>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <mutex>
#include <new>
#include <string>
#include <vector>
#include <fftw3.h>
using namespace std;
using namespace std::chrono_literals;
namespace ARDOUR { std::mutex fft_planner_lock; }
namespace PBD { struct Mutex { using Lock = lock_guard<std::mutex>; }; }
using Sample = float;
using samplepos_t = int64_t;
using samplecnt_t = int64_t;
void require(bool ok, const char* error) { if (!ok) { fprintf(stderr, "%s", error); exit(2); } }
/*SELECTION*/
};
namespace Gdk { struct Color {}; }
class FFTGraph;
/*RESULT*/
class FFTGraph {
public:
    const unsigned _windowSize = SelectionFFT::width;
    float *_hanning, *_in, *_out;
    fftwf_plan _plan;
    unsigned windowSize() { return _windowSize; }
    FFTResult result() { return FFTResult(this, Gdk::Color(), "test"); }
    FFTGraph() {
        /*GRAPH*/
        _in = (float*) fftwf_malloc(_windowSize * sizeof(float));
        _out = (float*) fftwf_malloc(_windowSize * sizeof(float));
        _plan = fftwf_plan_r2r_1d(_windowSize, _in, _out, FFTW_R2HC, FFTW_MEASURE);
    }
    ~FFTGraph() {
        fftwf_destroy_plan(_plan);
        fftwf_free(_out); fftwf_free(_in);
        free(_hanning);
    }
};
/*ANALYZE*/
#define LIBARDOUR_API
/*BASE*/
/*RTA*/
/*FILTER*/
template<typename T> T get() {
    T value;
    require(fread(&value, sizeof(value), 1, stdin) == 1, "read");
    return value;
}
template<typename T> void put(T value) {
    require(fwrite(&value, sizeof(value), 1, stdout) == 1, "write");
}
void selection(unsigned rate, unsigned channels, unsigned ranges) {
    SelectionFFT selection(rate);
    FFTGraph gtk;
    auto row = gtk.result();
    for (unsigned j = 0; j < ranges; ++j) {
        auto n = get<uint32_t>();
        vector<float> pcm(n * channels);
        require(fread(pcm.data(), sizeof(float), pcm.size(), stdin) == pcm.size(), "range");
        selection.consume(0, n, channels,
            [&](float* buf, float*, float*, int64_t pos, int64_t len, unsigned c) {
                for (int64_t i = 0; i < len; ++i) buf[i] = pcm[(pos+i) * channels + c];
                row.analyzeWindow(buf);
                return len;
            });
    }
    row.finalize();
    put(uint32_t(selection.windows));
    for (int i = 0; i < SelectionFFT::bins; ++i) {
        auto& p = selection.points[i];
        put(int16_t(SelectionFFT::deci(p.low)));
        put(int16_t(SelectionFFT::deci(p.sum / selection.windows)));
        put(int16_t(SelectionFFT::deci(p.high)));
        put(row.minAt(i, false)); put(row.avgAt(i, false)); put(row.maxAt(i, false));
    }
}
void rta(unsigned rate, unsigned channels, unsigned steps) {
    using T = PerceptualAnalyzer;
    auto speed = get<uint32_t>();
    auto warp = get<uint32_t>();
    require(channels <= 2, "stereo fixtures");
    alignas(T) unsigned char storage[2][sizeof(T)] = {};
    T* filters[2];
    for (unsigned i = 0; i < channels; ++i) {
        auto f = filters[i] = new (storage[i]) T(rate, 8192);
        f->set_wfact(static_cast<T::Warp>(warp));
        f->set_speed(static_cast<T::Speed>(speed));
        fill_n(f->ipdata(), 8192, 0.f);
    }
    for (unsigned step = 0; step < steps; ++step) {
        for (unsigned j = 0; j < 2048; ++j) {
            for (unsigned c = 0; c < channels; ++c) {
                filters[c]->ipdata()[(step % 4) * 2048 + j] = get<float>();
            }
        }
        for (unsigned c = 0; c < channels; ++c) filters[c]->process(2048);
        for (int i = 1; i <= filters[0]->fftlen(); ++i) {
            float hz = filters[0]->freq_at_bin(i);
            if (hz < 15.f || hz > 22000.f) continue;
            put(hz);
            for (bool pink : {true,false}) {
                float peak = -150.f;
                for (unsigned c = 0; c < channels; ++c) {
                    float db = filters[c]->power_at_bin(i, 1.f, pink);
                    if (std::isfinite(db)) peak = max(peak,db);
                }
                put(int16_t(lround(10.f * min(peak,60.f))));
            }
        }
    }
    for (unsigned c = 0; c < channels; ++c) filters[c]->~T();
}
int main() {
    auto mode = get<uint32_t>();
    auto rate = get<uint32_t>();
    auto channels = get<uint32_t>();
    auto n = get<uint32_t>();
    if (mode == 0) selection(rate, channels, n);
    else rta(rate, channels, n);
    return 0;
}
"#;

fn run(exe: &Path, write: impl FnOnce(&mut BufWriter<&mut fs::File>)) -> Vec<u8> {
    let mut file = tempfile::tempfile().unwrap();
    let mut writer = BufWriter::new(&mut file);
    write(&mut writer);
    writer.flush().unwrap();
    drop(writer);
    file.rewind().unwrap();
    let response = Command::new(exe).stdin(file).output().unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    response.stdout
}

fn read<const N: usize>(bytes: &mut &[u8]) -> [u8; N] {
    let (value, rest) = bytes.split_first_chunk().unwrap();
    *bytes = rest;
    *value
}

#[derive(Default, Debug)]
struct Errors {
    points: usize,
    strong: usize,
    max_tenths: i16,
    low_amplitude: f64,
}

impl Errors {
    fn compare(&mut self, a: i16, b: i16) {
        self.points += 1;
        if a.max(b) >= -1000 {
            self.strong += 1;
            self.max_tenths = self.max_tenths.max((a - b).abs());
        } else {
            // Different FFT algorithms have different roundoff floors.
            // Compare residual linear amplitudes rather than logs near zero.
            let amp = |v| 10.0_f64.powf(f64::from(v) / 200.0);
            self.low_amplitude = self.low_amplitude.max((amp(a) - amp(b)).abs());
        }
    }
}

fn selections(exe: &Path) {
    let mut engine = Errors::default();
    let mut gtk = Errors::default();
    let mut compare = |rate: u32, channels: u16, ranges: Vec<Vec<f32>>| {
        let input = run(exe, |out| {
            for n in [0, rate, u32::from(channels), ranges.len() as u32] {
                out.write_all(&n.to_ne_bytes()).unwrap();
            }
            for pcm in &ranges {
                let frames = pcm.len() as u32 / u32::from(channels);
                out.write_all(&frames.to_ne_bytes()).unwrap();
                for value in pcm {
                    out.write_all(&value.to_ne_bytes()).unwrap();
                }
            }
        });
        let mut bytes = &input[..];
        let mut fft = SelectionFft::new(rate, channels).unwrap();
        for pcm in &ranges {
            for block in pcm.chunks(257 * usize::from(channels)) {
                fft.push_interleaved(block).unwrap();
            }
            fft.end_range().unwrap();
        }
        let row = fft.finish().unwrap();
        assert_eq!(u64::from(u32::from_ne_bytes(read(&mut bytes))), row.windows);
        let mut peak = (-200.0, 0);
        for i in 0..SELECTION_BINS {
            let actual = [row.min[i], row.mean[i], row.max[i]];
            for x in actual {
                engine.compare(x, i16::from_ne_bytes(read(&mut bytes)));
            }
            for (j, x) in actual.into_iter().enumerate() {
                let expected = f32::from_ne_bytes(read(&mut bytes));
                if j == 1 && expected > peak.0 {
                    peak = (expected, i);
                }
                gtk.compare(x, (10.0 * expected).round() as i16);
            }
        }
        assert!(bytes.is_empty());
        if let Some(p) = row.peak {
            assert_eq!(p.bin, peak.1);
            assert!((p.dbfs - f64::from(peak.0)).abs() < 0.0001);
            println!(
                "{rate} Hz, {} windows, peak {:.6} Hz at {:.6} dBFS",
                row.windows, p.hz, p.dbfs
            );
        } else {
            assert_eq!(peak.0, -200.0);
        }
    };
    let n = SELECTION_SIZE;
    compare(
        48000,
        1,
        vec![
            (0..n)
                .map(|i| (0.5 * (TAU * i as f64 / 32.0).sin()) as f32)
                .collect(),
        ],
    );
    compare(
        44100,
        2,
        [2 * n + 123, n / 3]
            .map(|len| {
                (0..len)
                    .flat_map(|i| {
                        let t = TAU * i as f64 / 44100.0;
                        let v = (0.6 * (997.0 * t).sin() + 0.05 * (5801.0 * t).sin()) as f32;
                        [v, -v]
                    })
                    .collect()
            })
            .to_vec(),
    );
    compare(
        96000,
        2,
        vec![
            (0..n + 1)
                .flat_map(|i| {
                    let t = TAU * i as f64 / 96000.0;
                    [
                        (0.8 * (14000.0 * t).sin() + 0.02) as f32,
                        (0.4 * (3119.0 * t).cos()) as f32,
                    ]
                })
                .collect(),
        ],
    );
    let mut seed = 173_u32;
    compare(
        32000,
        1,
        vec![
            (0..n * 3)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    seed as f32 / u32::MAX as f32 - 0.5
                })
                .collect(),
        ],
    );
    compare(192000, 2, vec![vec![0.0; 2 * n + 2]]);
    compare(48000, 1, vec![vec![1.0]]);
    println!("SelectionFFT {engine:?}, GTK FFTResult {gtk:?}");
    for e in [engine, gtk] {
        assert!(e.max_tenths <= 1);
        assert!(e.low_amplitude < 5e-7);
    }
}

fn perceptual(exe: &Path) {
    use RtaSpeed::*;
    use RtaWarp::*;
    let mut pink = Errors::default();
    let mut flat = Errors::default();
    let mut max_hz = 0.0_f32;
    for (s, speed) in [Rapid, Fast, Moderate, Slow, Noise].into_iter().enumerate() {
        for (w, warp) in [Bark, Medium, High].into_iter().enumerate() {
            let rate = [44100, 48000, 96000][(s + w) % 3];
            let mut rta = Rta::new(rate, 2, speed, warp).unwrap();
            let steps = 7;
            let data: Vec<f32> = (0..steps * RTA_STEP)
                .flat_map(|i| {
                    let t = TAU * i as f64 / f64::from(rate);
                    match i / RTA_STEP {
                        0 | 6 => [0.0, 0.0],
                        3 if i % RTA_STEP == 0 => [-1.25, 0.5],
                        _ => [
                            (0.55 * (1000.0 * t).sin()) as f32,
                            (0.17 * (6193.0 * t).cos()) as f32,
                        ],
                    }
                })
                .collect();
            let input = run(exe, |out| {
                for n in [1, rate, 2, steps as u32, s as u32, w as u32] {
                    out.write_all(&n.to_ne_bytes()).unwrap();
                }
                for v in &data {
                    out.write_all(&v.to_ne_bytes()).unwrap();
                }
            });
            let mut bytes = &input[..];
            for block in data.chunks(2 * RTA_STEP) {
                for chunk in block.chunks(514) {
                    rta.push_interleaved(chunk).unwrap();
                }
                let row = rta.latest().unwrap();
                for i in 0..row.hz.len() {
                    let hz = f32::from_ne_bytes(read(&mut bytes));
                    max_hz = max_hz.max((hz - row.hz[i]).abs());
                    pink.compare(row.tenths[i], i16::from_ne_bytes(read(&mut bytes)));
                    flat.compare(row.flat_tenths[i], i16::from_ne_bytes(read(&mut bytes)));
                }
            }
            assert!(bytes.is_empty());
        }
    }
    println!("RTA frequencies {max_hz} Hz, native display {pink:?}, flat {flat:?}");
    assert!(max_hz <= 0.002);
    for e in [pink, flat] {
        assert!(e.max_tenths <= 2);
        assert!(e.low_amplitude < 5e-7);
    }
}

#[test]
#[ignore = "requires Ardour source tree, C++17 and FFTW3f"]
fn selection_and_rta_match_current_native_code() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("spectrum-native");
    compile(&exe);
    selections(&exe);
    perceptual(&exe);
}
