// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02. Link only the checked-in Vamp meter. No plug-in discovery,
//! audio hardware, running Ardour or static Radour library is required.
use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "requires C++17 and Vamp SDK"]
fn native_true_peak_finish_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("vamp-tail");
    let status = Command::new("c++")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .args([
            "-std=c++17",
            "-O2",
            "-ffp-contract=off",
            "-fno-fast-math",
            "-Ilibs/vamp-plugins",
            "rust-daw/crates/audio/tests/loudness_vamp.cc",
            "libs/vamp-plugins/TruePeak.cpp",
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
