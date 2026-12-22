use std::path::PathBuf;
use std::process::Command;

use lumen_ui::{CliAction, CliArgs, CliError, format_help, format_version, parse_cli_args};

#[test]
fn cli_default_empty_args() {
    let action = parse_cli_args(Vec::<&str>::new()).expect("empty args should succeed");
    assert_eq!(
        action,
        CliAction::Run(CliArgs {
            no_session: false,
            bench_exit_after_frame: false,
            bench_log: None,
            paths: Vec::new(),
        })
    );
}

#[test]
fn cli_version_long_and_short_flags() {
    let expected = format!("lumen {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(format_version(), expected);
    assert_eq!(
        parse_cli_args(["--version"]).unwrap(),
        CliAction::Version(expected.clone())
    );
    assert_eq!(
        parse_cli_args(["-V"]).unwrap(),
        CliAction::Version(expected.clone())
    );
    // --version after valid flags still short-circuits cleanly.
    assert_eq!(
        parse_cli_args(["--no-session", "--version", "ignored.rs"]).unwrap(),
        CliAction::Version(expected)
    );
}

#[test]
fn cli_help_long_and_short_flags_list_all_supported_options() {
    let help = format_help();
    for token in [
        "--version",
        "-V",
        "--help",
        "-h",
        "--no-session",
        "--bench-exit-after-frame",
        "--bench-log <PATH>",
        "[PATH...]",
    ] {
        assert!(help.contains(token), "help output missing {token}: {help}");
    }

    assert_eq!(
        parse_cli_args(["--help"]).unwrap(),
        CliAction::Help(help.clone())
    );
    assert_eq!(parse_cli_args(["-h"]).unwrap(), CliAction::Help(help));
}

#[test]
fn cli_no_session_and_positional_paths() {
    let action = parse_cli_args(["--no-session", "src/main.rs", "Cargo.toml"]).unwrap();
    assert_eq!(
        action,
        CliAction::Run(CliArgs {
            no_session: true,
            bench_exit_after_frame: false,
            bench_log: None,
            paths: vec![PathBuf::from("src/main.rs"), PathBuf::from("Cargo.toml")],
        })
    );
}

#[test]
fn cli_bench_exit_after_frame_forces_no_session_automatically() {
    let action = parse_cli_args(["--bench-exit-after-frame"]).unwrap();
    assert_eq!(
        action,
        CliAction::Run(CliArgs {
            no_session: true,
            bench_exit_after_frame: true,
            bench_log: None,
            paths: Vec::new(),
        })
    );
}

#[test]
fn cli_bench_log_supports_separate_and_equals_syntax_and_rejects_missing_value() {
    let separate = parse_cli_args([
        "--bench-exit-after-frame",
        "--bench-log",
        "/tmp/lumen_bench.log",
        "file.rs",
    ])
    .unwrap();
    assert_eq!(
        separate,
        CliAction::Run(CliArgs {
            no_session: true,
            bench_exit_after_frame: true,
            bench_log: Some(PathBuf::from("/tmp/lumen_bench.log")),
            paths: vec![PathBuf::from("file.rs")],
        })
    );

    let equals = parse_cli_args(["--bench-log=C:\\Temp\\bench.txt"]).unwrap();
    assert_eq!(
        equals,
        CliAction::Run(CliArgs {
            no_session: false,
            bench_exit_after_frame: false,
            bench_log: Some(PathBuf::from("C:\\Temp\\bench.txt")),
            paths: Vec::new(),
        })
    );

    assert_eq!(
        parse_cli_args(["--bench-log"]),
        Err(CliError::MissingValue("--bench-log"))
    );
    assert_eq!(
        parse_cli_args(["--bench-log="]),
        Err(CliError::MissingValue("--bench-log"))
    );
    assert_eq!(
        parse_cli_args(["--bench-log", ""]),
        Err(CliError::MissingValue("--bench-log"))
    );
}

#[test]
fn cli_double_dash_treats_dash_prefixed_arguments_as_file_paths() {
    let action = parse_cli_args([
        "--no-session",
        "--",
        "-leading-dash.rs",
        "--version",
        "--unknown-flag.txt",
    ])
    .unwrap();
    assert_eq!(
        action,
        CliAction::Run(CliArgs {
            no_session: true,
            bench_exit_after_frame: false,
            bench_log: None,
            paths: vec![
                PathBuf::from("-leading-dash.rs"),
                PathBuf::from("--version"),
                PathBuf::from("--unknown-flag.txt"),
            ],
        })
    );
}

#[test]
fn cli_unknown_flags_return_descriptive_error() {
    for bad in ["--foo", "-x", "--unknown=1"] {
        let err = parse_cli_args([bad]).expect_err("unknown flag must fail");
        assert_eq!(err, CliError::UnknownFlag(bad.to_string()));
        let msg = err.to_string();
        assert!(msg.contains(bad), "error message should name flag: {msg}");
    }
}

#[test]
fn binary_headless_version_help_and_unknown_flag_exit_codes() {
    let bin = env!("CARGO_BIN_EXE_lumen-ui");

    // Run without DISPLAY / WAYLAND_DISPLAY to prove --version and --help exit 0
    // before touching EventLoop, windowing, or sessions.
    let ver_out = Command::new(bin)
        .arg("--version")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("run lumen-ui --version");
    assert!(ver_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&ver_out.stdout).trim(),
        format!("lumen {}", env!("CARGO_PKG_VERSION"))
    );

    let help_out = Command::new(bin)
        .arg("--help")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("run lumen-ui --help");
    assert!(help_out.status.success());
    let help_stdout = String::from_utf8_lossy(&help_out.stdout);
    assert!(help_stdout.contains("--bench-exit-after-frame"));
    assert!(help_stdout.contains("--bench-log <PATH>"));

    let bad_out = Command::new(bin)
        .arg("--definitely-unknown-flag")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("run lumen-ui --definitely-unknown-flag");
    assert!(!bad_out.status.success());
    let bad_stderr = String::from_utf8_lossy(&bad_out.stderr);
    assert!(bad_stderr.contains("--definitely-unknown-flag"));
}
