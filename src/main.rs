#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod gfx;
mod i18n;
mod player;
mod textures;
mod ui;

use app::{AppEvent, LaunchConfig, PlayerApp};
use std::path::PathBuf;
use winit::event_loop::EventLoop;

fn parse_args() -> Result<Option<LaunchConfig>, String> {
    let mut cfg = LaunchConfig {
        initial_model: None,
        start_transparent: false,
        start_topmost: false,
    };

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "p2l-player — Lightweight .p2lrt & Cubism player\n\
                     Usage: p2l-player [MODEL_PATH] [--transparent] [--topmost]\n\n\
                     Options:\n\
                       --transparent  Start in frameless transparent desktop mode\n\
                       --topmost      Keep window always on top\n\
                       -h, --help     Show this help message"
                );
                return Ok(None);
            }
            "--transparent" => cfg.start_transparent = true,
            "--topmost" => cfg.start_topmost = true,
            other if other.starts_with('-') => {
                return Err(format!("Unknown option: {other} (use --help)"));
            }
            path => {
                cfg.initial_model = Some(PathBuf::from(path));
            }
        }
    }
    Ok(Some(cfg))
}

fn main() {
    let config = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("Failed to create event loop");
    let proxy = event_loop.create_proxy();
    let mut app = PlayerApp::new(config, proxy);
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("Event loop exited with error: {e}");
    }
}
