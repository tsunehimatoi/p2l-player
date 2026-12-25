#![cfg_attr(all(target_os = "windows", not(debug_assertions), not(test)), windows_subsystem = "windows")]

mod app;
#[cfg(test)]
mod bench_real;
mod fast_io;
mod fast_rig;
mod fps;
mod gfx;
mod grid;
mod i18n;
mod player;
mod prof;
mod scanner;
mod security;
mod textures;
mod ui;

use app::{AppEvent, LaunchConfig, PlayerApp};
use gfx::RequestedBackend;
use std::path::PathBuf;
use winit::event_loop::EventLoop;

const HELP_TEXT: &str = "p2l-player — Lightweight .p2lrt & Cubism player\n\
Usage: p2l-player [MODEL_OR_DIR_PATH] [--grid] [--backend=<BACKEND>] [--gpu=<GPU>] [--transparent] [--topmost]\n\n\
Options:\n\
  --grid         Recursively scan a directory and open tiled grid view\n\
  --backend=<auto|d3d12|d3d11|metal|opengl|vulkan|software>\n\
                 Select GPU rendering backend (default: auto)\n\
  --gpu=<auto|0xLUID|INDEX>\n\
                 Select GPU adapter by hex LUID or 0-based adapter index (default: auto)\n\
  --transparent  Start in frameless transparent desktop mode\n\
  --topmost      Keep window always on top\n\
  -h, --help     Show this help message";

fn parse_gpu_arg(value: &str) -> Result<Option<u64>, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16)
            .map(Some)
            .map_err(|_| format!("Invalid --gpu hex LUID '{value}'"));
    }
    let num = trimmed
        .parse::<u64>()
        .map_err(|_| format!("Invalid --gpu value '{value}' (expected auto, 0xLUID, or index)"))?;
    // Small integers (0..=64) act as 0-based adapter indices into `enumerate_gpu_adapters()`;
    // larger decimal numbers are treated as literal adapter LUIDs.
    if num <= 64 {
        let adapters = gfx::enumerate_gpu_adapters();
        if let Some(a) = adapters.get(num as usize) {
            return Ok(Some(a.luid));
        }
    }
    Ok(Some(num))
}

fn parse_args_from<I>(args: I) -> Result<Option<LaunchConfig>, String>
where
    I: IntoIterator<Item = String>,
{
    let mut cfg = LaunchConfig {
        initial_model: None,
        start_grid: false,
        start_transparent: false,
        start_topmost: false,
        backend: RequestedBackend::Auto,
        gpu_luid: None,
    };

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                return Ok(None);
            }
            "--grid" => cfg.start_grid = true,
            "--transparent" => cfg.start_transparent = true,
            "--topmost" => cfg.start_topmost = true,
            "--backend" => {
                let Some(val) = iter.next() else {
                    return Err("Missing value for --backend (use --help)".to_string());
                };
                cfg.backend = RequestedBackend::parse(&val)?;
            }
            other if other.starts_with("--backend=") => {
                let val = &other["--backend=".len()..];
                cfg.backend = RequestedBackend::parse(val)?;
            }
            "--gpu" => {
                let Some(val) = iter.next() else {
                    return Err("Missing value for --gpu (use --help)".to_string());
                };
                cfg.gpu_luid = parse_gpu_arg(&val)?;
            }
            other if other.starts_with("--gpu=") => {
                let val = &other["--gpu=".len()..];
                cfg.gpu_luid = parse_gpu_arg(val)?;
            }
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

fn parse_args() -> Result<Option<LaunchConfig>, String> {
    let parsed = parse_args_from(std::env::args().skip(1))?;
    if parsed.is_none() {
        println!("{HELP_TEXT}");
    }
    Ok(parsed)
}

fn main() {
    prof::init();
    prof::mark("main:start");
    let config = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };

    // Start GPU device/pipeline init, Cubism Core discovery, and initial model I/O + PNG decoding
    // immediately before `EventLoop::build()` and window creation so all three run in parallel.
    let preinit_gpu = gfx::PreinitGpu::start_with_gpu(config.backend, config.gpu_luid);
    let early_model = if config.start_grid {
        None
    } else {
        config.initial_model.clone()
    };
    let early = app::start_early_startup(early_model);

    let t_el = std::time::Instant::now();
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("Failed to create event loop");
    prof::span_ms("main:event_loop_build", t_el);
    let proxy = event_loop.create_proxy();
    let mut app = PlayerApp::new(config, proxy, early, preinit_gpu);
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("Event loop exited with error: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> String {
        v.to_string()
    }

    #[test]
    fn parse_cli_backend_equals_and_split() {
        let cfg = parse_args_from([s("model.moc3"), s("--backend=d3d11"), s("--topmost")])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.initial_model, Some(PathBuf::from("model.moc3")));
        assert_eq!(cfg.backend, RequestedBackend::D3d11);
        assert!(cfg.start_topmost);
        assert!(!cfg.start_transparent);

        let cfg2 = parse_args_from([s("--backend"), s("vulkan"), s("--transparent"), s("--grid")])
            .unwrap()
            .unwrap();
        assert_eq!(cfg2.backend, RequestedBackend::Vulkan);
        assert!(cfg2.start_transparent);
        assert!(cfg2.start_grid);
    }

    #[test]
    fn parse_cli_help_and_errors() {
        assert!(parse_args_from([s("--help")]).unwrap().is_none());
        assert!(parse_args_from([s("--backend=invalid")]).is_err());
        assert!(parse_args_from([s("--backend")]).is_err());
        assert!(parse_args_from([s("--gpu")]).is_err());
        assert!(parse_args_from([s("--gpu=not_a_gpu")]).is_err());
        assert!(parse_args_from([s("--unknown")]).is_err());

        let cfg = parse_args_from([s("--gpu=0x1a2b"), s("--backend=d3d12")])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.gpu_luid, Some(0x1a2b));
        let cfg_auto = parse_args_from([s("--gpu"), s("auto")]).unwrap().unwrap();
        assert_eq!(cfg_auto.gpu_luid, None);
    }
}
