use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliArgs {
    pub no_session: bool,
    pub bench_exit_after_frame: bool,
    pub bench_log: Option<PathBuf>,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Version(String),
    Help(String),
    Run(CliArgs),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    UnknownFlag(String),
    MissingValue(&'static str),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFlag(flag) => {
                write!(f, "unknown option '{flag}' (run with '--help' for usage)")
            }
            Self::MissingValue(flag) => {
                write!(f, "option '{flag}' requires a <PATH> value")
            }
        }
    }
}

impl std::error::Error for CliError {}

pub fn format_version() -> String {
    format!("lumen {}", env!("CARGO_PKG_VERSION"))
}

pub fn format_help() -> String {
    concat!(
        "Usage: lumen [OPTIONS] [--] [PATH...]\n",
        "\n",
        "Arguments:\n",
        "  [PATH...]                  Files or workspace directory to open\n",
        "\n",
        "Options:\n",
        "  -V, --version              Print version information and exit\n",
        "  -h, --help                 Print this help message and exit\n",
        "      --no-session           Skip restoring and saving workspace sessions\n",
        "      --bench-exit-after-frame\n",
        "                             Render one presented frame, report startup_ms, and exit\n",
        "      --bench-log <PATH>     Write benchmark metrics (e.g. startup_ms) to <PATH>"
    )
    .to_string()
}

/// Parses command-line arguments after `argv[0]` (e.g. `std::env::args_os().skip(1)`).
pub fn parse_cli_args<I, S>(args: I) -> Result<CliAction, CliError>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut parsed = CliArgs::default();
    let mut end_of_flags = false;
    let mut iter = args.into_iter().map(Into::into);

    while let Some(arg) = iter.next() {
        if end_of_flags {
            parsed.paths.push(PathBuf::from(arg));
            continue;
        }

        if let Some(s) = arg.to_str() {
            match s {
                "--" => {
                    end_of_flags = true;
                }
                "--version" | "-V" => {
                    return Ok(CliAction::Version(format_version()));
                }
                "--help" | "-h" => {
                    return Ok(CliAction::Help(format_help()));
                }
                "--no-session" => {
                    parsed.no_session = true;
                }
                "--bench-exit-after-frame" => {
                    parsed.bench_exit_after_frame = true;
                    parsed.no_session = true;
                }
                "--bench-log" => {
                    let Some(val) = iter.next() else {
                        return Err(CliError::MissingValue("--bench-log"));
                    };
                    if val.is_empty() {
                        return Err(CliError::MissingValue("--bench-log"));
                    }
                    parsed.bench_log = Some(PathBuf::from(val));
                }
                _ if s.starts_with("--bench-log=") => {
                    let val = &s["--bench-log=".len()..];
                    if val.is_empty() {
                        return Err(CliError::MissingValue("--bench-log"));
                    }
                    parsed.bench_log = Some(PathBuf::from(val));
                }
                "-" => {
                    parsed.paths.push(PathBuf::from("-"));
                }
                _ if s.starts_with('-') => {
                    return Err(CliError::UnknownFlag(s.to_string()));
                }
                _ => {
                    parsed.paths.push(PathBuf::from(arg));
                }
            }
        } else if arg.as_encoded_bytes().starts_with(b"-") && arg.as_encoded_bytes().len() > 1 {
            return Err(CliError::UnknownFlag(arg.to_string_lossy().into_owned()));
        } else {
            parsed.paths.push(PathBuf::from(arg));
        }
    }

    if parsed.bench_exit_after_frame {
        parsed.no_session = true;
    }

    Ok(CliAction::Run(parsed))
}
