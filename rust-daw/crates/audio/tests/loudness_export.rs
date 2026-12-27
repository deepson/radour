// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-02. Standalone ownership test against the actual ExportAnalysis header.
//! Only the session's sample typedefs are substituted.
use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "requires C++17"]
fn export_analysis_owns_its_graphs() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("export-copy");
    std::fs::create_dir(dir.path().join("ardour")).unwrap();
    std::fs::write(
        dir.path().join("ardour/types.h"),
        "#include <cstdint>\nnamespace ARDOUR {
            using samplecnt_t = int64_t;
            struct PeakData { float min, max; };
        }",
    )
    .unwrap();
    let mut compiler = Command::new("c++");
    compiler
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
        .args(["-std=c++17", "-Wall", "-Wextra", "-pedantic", "-I"])
        .arg(dir.path())
        .arg("-Ilibs/ardour");
    if std::env::var_os("RADOUR_EXPORT_SANITIZE").is_some() {
        compiler.args([
            "-O1",
            "-fsanitize=address,undefined",
            "-fno-sanitize-recover=all",
            "-fno-omit-frame-pointer",
        ]);
    }
    let status = compiler
        .args(["rust-daw/crates/audio/tests/loudness_export.cc", "-o"])
        .arg(&exe)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(Command::new(exe).status().unwrap().success());
}
