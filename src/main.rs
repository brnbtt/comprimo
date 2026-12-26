#![windows_subsystem = "windows"]

mod blocks;
mod config;
mod encode;
mod ffmpeg;
mod gpu;
mod icon;
mod install;
mod motion;
mod paths;
#[cfg(feature = "preview")]
mod preview;
mod probe;
mod settings;
mod sound;
mod theme;
mod ui;
mod win;

use std::path::PathBuf;

use config::Config;
use paths::APP;
use settings::Start;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let quiet = args.iter().any(|a| a == "--quiet");
    win::block_overlay_injection();
    if matches!(args.first().map(String::as_str), None | Some("settings" | "compress")) {
        install::refresh_menu_icons();
    }

    let result = match args.first().map(String::as_str) {
        None | Some("settings") => settings::run(Start::Settings),
        Some("compress") => compress(&args[1..]),
        Some("sounds") => {
            sound::demo();
            Ok(())
        }
        Some("install") if quiet => install::install(&Config::load()).map_err(|e| install::plain_words(&e)),
        Some("install") => settings::run(Start::Install),
        Some("uninstall") if quiet => {
            install::uninstall();
            install::finish_uninstall();
            Ok(())
        }
        Some("uninstall") => settings::run(Start::Uninstall),
        Some(other) => Err(format!(
            "Unknown command: {other}\n\nUsage:\n  {APP} [settings]\n  {APP} compress [--size MB] <video>\n  {APP} install [--quiet]\n  {APP} uninstall [--quiet]"
        )),
    };

    if let Err(e) = result {
        if !quiet {
            win::error_box(&e);
        }
        std::process::exit(1);
    }
}

fn compress(args: &[String]) -> Result<(), String> {
    let cfg = Config::load();
    let mut size = cfg.default_mb;
    let mut input = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--size" => {
                let v = it.next().ok_or("--size needs a value in MB")?;
                if v != "default" {
                    size = v.parse::<f64>().ok().filter(|s| *s > 0.0).ok_or(format!("Invalid size: {v}"))?;
                }
            }
            _ => input = Some(PathBuf::from(arg)),
        }
    }
    let input = input.ok_or("No video file given.")?;
    if !input.is_file() {
        return Err(format!("File not found:\n{}", input.display()));
    }
    win::kill_children_on_exit();
    ui::run_compress(input, size, cfg.sounds)
}
