// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional owner-boundary comparison. Build radour-analysis first and
//! set RADOUR_ANALYSIS_LIB to the resulting absolute static-library path.
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn section<'a>(s: &'a str, begin: &str, end: &str) -> &'a str {
    let source = &s[s.find(begin).expect("reference start changed")..];
    &source[..source.find(end).expect("reference end changed")]
}

#[test]
#[ignore = "requires a built staticlib, Ardour sources, C++17, JSON headers and FFTW3f"]
fn host_taps_match_native_rta_on_common_ring_buffers() {
    let lib = std::env::var_os("RADOUR_ANALYSIS_LIB").expect("set RADOUR_ANALYSIS_LIB");
    assert!(Path::new(&lib).is_absolute() && Path::new(&lib).is_file());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let header = fs::read_to_string(root.join("libs/ardour/ardour/dsp_filter.h")).unwrap();
    let source = fs::read_to_string(root.join("libs/ardour/dsp_filter.cc")).unwrap();
    let program = include_str!("rta_host.cc")
        .replace(
            "/*BASE*/",
            section(
                &header,
                "class LIBARDOUR_API SpectrumAnalyzer",
                "class LIBARDOUR_API FFTSpectrum",
            ),
        )
        .replace(
            "/*RTA*/",
            section(
                &header,
                "class LIBARDOUR_API PerceptualAnalyzer",
                "class LIBARDOUR_API StereoCorrelation",
            ),
        )
        .replace(
            "/*FILTER*/",
            section(
                &source,
                "PerceptualAnalyzer::Trace::Trace",
                "StereoCorrelation::StereoCorrelation",
            ),
        );
    let binary =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rta-host-{}", std::process::id()));
    let mut compiler = Command::new("c++")
        .current_dir(root)
        .args([
            "-std=c++17",
            "-O1",
            "-fno-fast-math",
            "-ffp-contract=off",
            "-pthread",
            "-Ilibs/pbd",
            "-Itools/lab/engine",
            "-x",
            "c++",
            "-",
            "-x",
            "none",
        ])
        .arg(lib)
        // Match build.py. The unrelated device paths in the static archive
        // must not pull audio drivers or their symbols into the probe.
        .args([
            "-Wl,--gc-sections",
            "-Wl,--exclude-libs,libradour_analysis.a",
            "-lfftw3f",
            "-ldl",
            "-lm",
            "-o",
        ])
        .arg(&binary)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    compiler
        .stdin
        .take()
        .unwrap()
        .write_all(program.as_bytes())
        .unwrap();
    assert!(compiler.wait().unwrap().success());
    let run = Command::new(&binary).status();
    fs::remove_file(binary).unwrap();
    assert!(run.unwrap().success());
}
