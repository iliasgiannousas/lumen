#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod quad_pipeline;
mod renderer;

use std::path::PathBuf;
use std::process::ExitCode;

use lumen_core::Document;
use lumen_ui::{editor_view, palette, quick_open, sidebar, terminal_view, theme};
use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::{App, LumenEvent, StartupOptions};

fn main() -> ExitCode {
    // Keep library modules referenced cleanly in the binary crate.
    let _ = (
        editor_view::FONT_SIZE_LOGICAL,
        palette::MAX_PALETTE_RESULTS,
        quick_open::MAX_PALETTE_RESULTS,
        sidebar::SIDEBAR_DEFAULT_WIDTH_LOGICAL,
        terminal_view::TERMINAL_PAD_X_LOGICAL,
        theme::CANVAS_BG.to_srgb_bytes(),
    );

    let mut no_session = false;
    let mut positional: Vec<PathBuf> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        if arg == "--no-session" {
            no_session = true;
        } else {
            positional.push(PathBuf::from(arg));
        }
    }

    let mut explicit_file_launch = false;
    let (doc, workspace_root, extra_files) = match positional.split_first() {
        Some((first, rest)) => {
            if first.is_dir() {
                (Document::new(), first.clone(), rest.to_vec())
            } else {
                explicit_file_launch = true;
                let doc = match Document::open_file(first) {
                    Ok(doc) => doc,
                    Err(err) => {
                        eprintln!(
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
            let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            (Document::new(), root, Vec::new())
        }
    };

    let event_loop = match EventLoop::<LumenEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(err) => {
            eprintln!("lumen: failed to create event loop: {err}");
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
            no_session,
            extra_files,
            explicit_file_launch,
        },
    );
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("lumen: event loop exited with error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
