use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconColorRole {
    Muted,
    Accent,
    Keyword,
    String,
    Function,
    Type,
    Number,
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIconSpec {
    pub tag: &'static str,
    pub color_role: IconColorRole,
}

pub fn file_icon_for_path(path: &Path, is_dir: bool) -> FileIconSpec {
    if is_dir {
        return FileIconSpec {
            tag: "DIR",
            color_role: IconColorRole::Accent,
        };
    }

    if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
        let lower_name = file_name.to_ascii_lowercase();
        if lower_name.starts_with(".git") {
            return FileIconSpec {
                tag: "GIT",
                color_role: IconColorRole::Number,
            };
        }
        if lower_name == "cargo.lock"
            || lower_name == "package-lock.json"
            || lower_name == "yarn.lock"
            || lower_name == "pnpm-lock.yaml"
        {
            return FileIconSpec {
                tag: "LCK",
                color_role: IconColorRole::Muted,
            };
        }
        if lower_name == "cargo.toml" {
            return FileIconSpec {
                tag: "TML",
                color_role: IconColorRole::String,
            };
        }
        if lower_name == "dockerfile" || lower_name.starts_with("dockerfile.") {
            return FileIconSpec {
                tag: "DCK",
                color_role: IconColorRole::Info,
            };
        }
        if lower_name == "makefile" || lower_name == "gnumakefile" {
            return FileIconSpec {
                tag: "MK",
                color_role: IconColorRole::Warning,
            };
        }
        if lower_name.starts_with("readme") {
            return FileIconSpec {
                tag: "MD",
                color_role: IconColorRole::Info,
            };
        }
        if lower_name.starts_with("license") {
            return FileIconSpec {
                tag: "LIC",
                color_role: IconColorRole::Muted,
            };
        }
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("rs") => FileIconSpec {
            tag: "RS",
            color_role: IconColorRole::Number,
        },
        Some("ts") | Some("mts") | Some("cts") => FileIconSpec {
            tag: "TS",
            color_role: IconColorRole::Function,
        },
        Some("tsx") => FileIconSpec {
            tag: "TSX",
            color_role: IconColorRole::Function,
        },
        Some("js") | Some("mjs") | Some("cjs") => FileIconSpec {
            tag: "JS",
            color_role: IconColorRole::Type,
        },
        Some("jsx") => FileIconSpec {
            tag: "JSX",
            color_role: IconColorRole::Type,
        },
        Some("py") | Some("pyi") => FileIconSpec {
            tag: "PY",
            color_role: IconColorRole::Info,
        },
        Some("go") => FileIconSpec {
            tag: "GO",
            color_role: IconColorRole::Function,
        },
        Some("c") => FileIconSpec {
            tag: "C",
            color_role: IconColorRole::Info,
        },
        Some("h") => FileIconSpec {
            tag: "H",
            color_role: IconColorRole::Keyword,
        },
        Some("cpp") | Some("cc") | Some("cxx") | Some("hpp") | Some("hh") | Some("hxx") => {
            FileIconSpec {
                tag: "CPP",
                color_role: IconColorRole::Info,
            }
        }
        Some("java") => FileIconSpec {
            tag: "JAV",
            color_role: IconColorRole::Warning,
        },
        Some("cs") => FileIconSpec {
            tag: "CS",
            color_role: IconColorRole::Keyword,
        },
        Some("rb") | Some("rake") | Some("gemspec") => FileIconSpec {
            tag: "RB",
            color_role: IconColorRole::Error,
        },
        Some("php") | Some("phtml") => FileIconSpec {
            tag: "PHP",
            color_role: IconColorRole::Keyword,
        },
        Some("toml") => FileIconSpec {
            tag: "TML",
            color_role: IconColorRole::String,
        },
        Some("json") | Some("jsonc") => FileIconSpec {
            tag: "JSN",
            color_role: IconColorRole::Type,
        },
        Some("yaml") | Some("yml") => FileIconSpec {
            tag: "YML",
            color_role: IconColorRole::String,
        },
        Some("md") | Some("markdown") => FileIconSpec {
            tag: "MD",
            color_role: IconColorRole::Info,
        },
        Some("sh") | Some("bash") | Some("zsh") | Some("fish") | Some("ps1") => FileIconSpec {
            tag: "SH",
            color_role: IconColorRole::String,
        },
        Some("html") | Some("htm") => FileIconSpec {
            tag: "HTM",
            color_role: IconColorRole::Number,
        },
        Some("css") | Some("scss") | Some("sass") => FileIconSpec {
            tag: "CSS",
            color_role: IconColorRole::Function,
        },
        Some("sql") => FileIconSpec {
            tag: "SQL",
            color_role: IconColorRole::Warning,
        },
        Some("xml") | Some("svg") => FileIconSpec {
            tag: "SVG",
            color_role: IconColorRole::Accent,
        },
        Some("lock") => FileIconSpec {
            tag: "LCK",
            color_role: IconColorRole::Muted,
        },
        Some("txt") | Some("log") => FileIconSpec {
            tag: "TXT",
            color_role: IconColorRole::Muted,
        },
        _ => FileIconSpec {
            tag: "FILE",
            color_role: IconColorRole::Muted,
        },
    }
}
