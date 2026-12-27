// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02. Real AudioGrapher reader and real Vamp implementations. The
//! loader and downstream sink are local test doubles. No FFI or session.
use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "requires C++17 and Vamp SDK headers"]
fn separate_true_peak_history_per_channel() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("stereo-reader");
    let status = Command::new("c++")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .args([
            "-std=c++17",
            "-O2",
            "-ffp-contract=off",
            "-fno-fast-math",
            "-Ilibs",
            "-Ilibs/pbd",
            "-Ilibs/audiographer",
            "rust-daw/crates/audio/tests/loudness_reader.cc",
            "libs/vamp-plugins/TruePeak.cpp",
            "libs/vamp-plugins/EBUr128.cpp",
            "libs/vamp-plugins/ebu_r128_proc.cc",
            "-lvamp-sdk",
            "-pthread",
            "-o",
        ])
        .arg(&exe)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(Command::new(exe).status().unwrap().success());
}
