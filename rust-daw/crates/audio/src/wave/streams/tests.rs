// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::fs;

#[test]
fn refusal_when_source_changes_or_output_appears_between_probe_and_publication() {
    for case in ["replaced", "modified", "collision", "parent"] {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let source = base.join("input.ogg");
        fs::write(&source, b"OggS\0input body").unwrap();
        let initial = Input::new(&source).unwrap();
        let parent = base.join("out");
        fs::create_dir(&parent).unwrap();
        let target = parent.join("new.wav");
        let out = Destination::new(&target).unwrap();
        let staged = out.wav().unwrap();
        match case {
            "replaced" => {
                let other = base.join("second");
                fs::write(&other, b"OggS\0input body").unwrap();
                fs::rename(&other, &source).unwrap();
            }
            "modified" => fs::write(&source, b"OggS\0shorter").unwrap(),
            "collision" => fs::write(&target, b"keep").unwrap(),
            "parent" => {
                fs::rename(&parent, base.join("moved")).unwrap();
                fs::create_dir(&parent).unwrap();
            }
            _ => unreachable!(),
        }
        let err = out.publish(staged, &initial).unwrap_err();
        if case == "collision" {
            assert_eq!(err.kind(), ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&target).unwrap(), b"keep");
        } else {
            assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
            if case == "parent" {
                assert_eq!(fs::read_dir(base.join("moved")).unwrap().count(), 0);
            }
        }
    }
}

#[test]
fn missing_protocol_is_explicit_and_untrusted_diagnostics_are_hidden() {
    let err = process::diagnostics(&mut &b"fd: Protocol not found\n"[..]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    assert!(err.to_string().contains("fd:"));
    let text = "private data".repeat(8192);
    let mut bytes = text.as_bytes();
    let err = process::diagnostics(&mut bytes).unwrap_err();
    assert!(bytes.is_empty());
    assert!(!err.to_string().contains("private data"));
}
