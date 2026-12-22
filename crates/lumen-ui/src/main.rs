#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod quad_pipeline;
mod renderer;

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use lumen_core::Document;
use lumen_ui::{
    CliAction, editor_view, palette, parse_cli_args, quick_open, sidebar, terminal_view, theme,
};
use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::{App, LumenEvent, StartupOptions};

fn main() -> ExitCode {
    let startup_instant = Instant::now();

    // Keep library modules referenced cleanly in the binary crate.
    let _ = (
        editor_view::FONT_SIZE_LOGICAL,
        palette::MAX_PALETTE_RESULTS,
        quick_open::MAX_PALETTE_RESULTS,
        sidebar::SIDEBAR_DEFAULT_WIDTH_LOGICAL,
        terminal_view::TERMINAL_PAD_X_LOGICAL,
        theme::CANVAS_BG.to_srgb_bytes(),
    );

    let cli = match parse_cli_args(std::env::args_os().skip(1)) {
        Ok(CliAction::Version(text)) => {
            let _ = writeln!(std::io::stdout(), "{text}");
            let _ = std::io::stdout().flush();
            return ExitCode::SUCCESS;
        }
        Ok(CliAction::Help(text)) => {
            let _ = writeln!(std::io::stdout(), "{text}");
            let _ = std::io::stdout().flush();
            return ExitCode::SUCCESS;
        }
        Ok(CliAction::Run(args)) => args,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "lumen: {err}");
            let _ = std::io::stderr().flush();
            return ExitCode::FAILURE;
        }
    };

    let mut explicit_file_launch = false;
    let (doc, workspace_root, extra_files) = match cli.paths.split_first() {
        Some((first, rest)) => {
            if first.is_dir() {
                (Document::new(), first.clone(), rest.to_vec())
            } else {
                explicit_file_launch = true;
                let doc = match Document::open_file(first) {
                    Ok(doc) => doc,
                    Err(err) => {
                        let _ = writeln!(
                            std::io::stderr(),
                            "lumen: failed to open '{}': {err}",
                            first.to_string_lossy()
                        );
                        return ExitCode::FAILURE;
                    }
                };
                let root = editor_view::resolve_workspace_root(first);
                (doc, root, rest.to_vec())
            }
        }
        None => {
            let fallback = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let root = if !cli.no_session && !cli.bench_exit_after_frame {
                let (mut cfg, _) = lumen_core::load_config();
                cfg.sanitize();
                if cfg.session.restore_on_startup {
                    lumen_core::load_last_workspace()
                        .filter(|p| p.is_dir())
                        .unwrap_or(fallback)
                } else {
                    fallback
                }
            } else {
                fallback
            };
            (Document::new(), root, Vec::new())
        }
    };

    let event_loop = match EventLoop::<LumenEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(err) => {
            let _ = writeln!(
                std::io::stderr(),
                "lumen: failed to create event loop: {err}"
            );
            return ExitCode::FAILURE;
        }
    };
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let mut app = App::new_with_options(
        doc,
        workspace_root,
        proxy,
        StartupOptions {
            no_session: cli.no_session,
            extra_files,
            explicit_file_launch,
            bench_exit_after_frame: cli.bench_exit_after_frame,
            bench_log: cli.bench_log,
            startup_instant: Some(startup_instant),
        },
    );
    if let Err(err) = event_loop.run_app(&mut app) {
        let _ = writeln!(
            std::io::stderr(),
            "lumen: event loop exited with error: {err}"
        );
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
