//! Regression tests for reporting unreadable targets as failed analysis (issue #987).

use binwalk::Binwalk;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BINWALK_BIN: &str = env!("CARGO_BIN_EXE_binwalk");

fn unique_log_path(label: &str) -> PathBuf {
    std::env::current_dir()
        .expect("failed to get current directory")
        .join(format!("binwalk_{label}_{}.json", std::process::id()))
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(BINWALK_BIN)
        .args(args)
        .output()
        .expect("failed to run binwalk binary")
}

#[test]
fn library_analyze_returns_error_for_directory() {
    let target = Path::new("tests").join("inputs");
    let binwalker = Binwalk::configure(
        Some(target.display().to_string()),
        None,
        None,
        None,
        None,
        false,
    )
    .expect("Binwalk initialization failed");

    let result = binwalker.analyze(&binwalker.base_target_file, false);
    assert!(
        result.is_err(),
        "analyzing a directory should return an error"
    );
}

#[test]
fn library_analyze_returns_error_for_missing_file() {
    let target = Path::new("tests")
        .join("inputs")
        .join("does-not-exist.bin");
    let binwalker = Binwalk::configure(
        Some(target.display().to_string()),
        None,
        None,
        None,
        None,
        false,
    )
    .expect("Binwalk initialization failed");

    let result = binwalker.analyze(&binwalker.base_target_file, false);
    assert!(
        result.is_err(),
        "analyzing a missing file should return an error"
    );
}

#[test]
fn library_analyze_succeeds_for_readable_file() {
    let target = Path::new("tests").join("inputs").join("gzip.bin");
    let binwalker = Binwalk::configure(
        Some(target.display().to_string()),
        None,
        None,
        None,
        None,
        false,
    )
    .expect("Binwalk initialization failed");

    let results = binwalker
        .analyze(&binwalker.base_target_file, false)
        .expect("analyzing a readable file should succeed");
    assert_eq!(results.file_path, binwalker.base_target_file);
    assert_eq!(results.file_map.len(), 1);
}

#[test]
fn cli_reports_unreadable_targets_as_errors() {
    let dir_log = unique_log_path("read_error_dir");
    let missing_log = unique_log_path("read_error_missing");
    let _ = std::fs::remove_file(&dir_log);
    let _ = std::fs::remove_file(&missing_log);

    let missing = Path::new("tests")
        .join("inputs")
        .join("does-not-exist.bin");
    let targets = [
        (Path::new("tests").display().to_string(), dir_log.clone()),
        (missing.display().to_string(), missing_log.clone()),
    ];

    for (target, log) in &targets {
        let output = run_cli(&["--quiet", "--log", log.to_str().unwrap(), target]);
        assert!(
            !output.status.success(),
            "binwalk should exit with a failure status for unreadable target {target}"
        );
        assert!(
            !log.exists(),
            "binwalk should not write a JSON analysis log for unreadable target {target}"
        );
    }

    let _ = std::fs::remove_file(&dir_log);
    let _ = std::fs::remove_file(&missing_log);
}

#[test]
fn cli_logs_and_succeeds_for_readable_file() {
    let target = Path::new("tests").join("inputs").join("gzip.bin");
    let log = unique_log_path("read_error_valid");
    let _ = std::fs::remove_file(&log);

    let output = run_cli(&[
        "--quiet",
        "--log",
        log.to_str().unwrap(),
        target.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "binwalk should succeed for a readable file"
    );

    let contents = std::fs::read_to_string(&log).expect("JSON log should exist");
    assert!(contents.contains("\"Analysis\""));
    assert!(contents.contains("\"file_map\""));
    let _ = std::fs::remove_file(&log);
}
