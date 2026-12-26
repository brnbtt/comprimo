use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

use crate::config::{Config, fmt_mb};
use crate::encode::CREATE_NO_WINDOW;
use crate::icon::Glyph;
use crate::paths::{self, APP, NAME};
use crate::{icon, win};

/// File types that get the right-click entry.
const EXTENSIONS: &[&str] =
    &["mp4", "mkv", "mov", "avi", "webm", "wmv", "flv", "m4v", "mpg", "mpeg", "ts", "mts", "m2ts", "3gp", "ogv"];

/// Explorer's "show a separator above this item" flag.
const ECF_SEPARATORBEFORE: u32 = 0x20;

fn uninstall_key() -> String {
    format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{APP}")
}

fn menu_key(ext: &str) -> String {
    format!(r"Software\Classes\SystemFileAssociations\.{ext}\shell\{APP}")
}

pub fn is_installed() -> bool {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(uninstall_key(), KEY_READ).is_ok()
        && paths::installed_exe().is_file()
}

/// The version Windows lists for the installed copy.
pub fn installed_version() -> Option<String> {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(uninstall_key()).ok()?.get_value("DisplayVersion").ok()
}

/// Why installing or saving didn't work, in one short sentence with what to do next.
pub fn plain_words(e: &io::Error) -> String {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    match e.raw_os_error() {
        Some(SHARING_VIOLATION | LOCK_VIOLATION) => {
            // Its settings, or a video being compressed.
            format!("Close {NAME}’s other window, then try again.")
        }
        _ if e.kind() == io::ErrorKind::StorageFull => "Your disk is full. Free some space, then try again.".into(),
        _ => format!("Windows didn’t let {NAME} save its files. Restart your PC, then try again."),
    }
}

/// Copies the running exe into the install folder and registers everything.
pub fn install(cfg: &Config) -> io::Result<()> {
    std::fs::create_dir_all(paths::install_dir())?;
    let target = paths::installed_exe();
    let current = std::env::current_exe()?;
    if !paths::same_path(&current, &target) {
        std::fs::copy(&current, &target)?;
    }
    write_icons();
    cfg.save()?;
    register_menu(&target, cfg)?;
    register_uninstaller(&target)
}

/// The app icon and the menu glyphs (both menu themes).
fn write_icons() {
    let _ = std::fs::create_dir_all(paths::icons_dir());
    let _ = std::fs::remove_file(paths::legacy_icon_file());
    let _ = std::fs::write(paths::icon_file(), icon::ico_bytes());
    for light in [false, true] {
        let _ = std::fs::remove_file(paths::legacy_settings_icon_file(light));
        for glyph in (1..=4).map(Glyph::Size) {
            let _ = std::fs::write(paths::menu_icon_file(glyph, light), icon::glyph_ico(glyph, light));
        }
    }
}

/// Context menus follow the Windows app theme; the menu glyphs come in a light and a dark ink.
fn light_menus() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .is_ok_and(|v| v != 0)
}

/// Re-registers the menu if its glyphs don't match the current theme (or are missing, e.g. after
/// updating from a version without them). Explorer can't swap them by itself, so this runs
/// whenever comprimo starts.
pub fn refresh_menu_icons() {
    if !is_installed() {
        return;
    }
    let level = Config::load().size_levels()[0];
    let expected = paths::menu_icon_file(Glyph::Size(level), light_menus());
    let current = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"{}\shell\00", menu_key("mp4")))
        .ok()
        .and_then(|item| item.get_value::<String, _>("Icon").ok());
    if current.as_deref() != Some(&*expected.display().to_string()) || !expected.is_file() {
        write_icons();
        let _ = register_menu(&paths::installed_exe(), &Config::load());
    }
}

/// Windows 11's short menu leaves out classic entries like ours: they're under "show more options".
pub fn needs_more_options() -> bool {
    let build = RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
        .ok()
        .and_then(|b| b.parse::<u32>().ok())
        .unwrap_or(0);
    let classic_forced = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32")
        .is_ok();
    build >= 22000 && !classic_forced
}

/// The right-click submenu: "default (20 MB)", one entry per preset, then "settings". Only sizes have an icon,
/// because theirs shows a value.
pub fn menu_entries(cfg: &Config) -> Vec<(String, String, Option<Glyph>)> {
    let levels = cfg.size_levels();
    let mut entries = vec![(
        format!("default ({} MB)", fmt_mb(cfg.default_mb)),
        "compress \"%1\"".to_string(),
        Some(Glyph::Size(levels[0])),
    )];
    for (preset, &level) in cfg.presets.iter().zip(&levels[1..]) {
        entries.push((
            format!("{} ({} MB)", preset.name, fmt_mb(preset.mb)),
            format!("compress --size {} \"%1\"", preset.mb),
            Some(Glyph::Size(level)),
        ));
    }
    entries.push(("settings".into(), "settings".into(), None));
    entries
}

pub fn register_menu(exe: &Path, cfg: &Config) -> io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let exe = exe.display().to_string();
    let icon = paths::icon_file();
    let entries = menu_entries(cfg);
    let light = light_menus();

    for ext in EXTENSIONS {
        let path = menu_key(ext);
        let _ = hkcu.delete_subkey_all(&path);
        let (root, _) = hkcu.create_subkey(&path)?;
        root.set_value("MUIVerb", &APP)?;
        root.set_value("SubCommands", &"")?;
        root.set_value("MultiSelectModel", &"Player")?;
        if icon.is_file() {
            root.set_value("Icon", &icon.display().to_string())?;
        }
        let last = entries.len() - 1;
        for (i, (label, args, glyph)) in entries.iter().enumerate() {
            let (item, _) = root.create_subkey(format!(r"shell\{i:02}"))?;
            item.set_value("MUIVerb", label)?;
            item.set_value("MultiSelectModel", &"Player")?;
            if let Some(glyph_file) = glyph.map(|g| paths::menu_icon_file(g, light)).filter(|f| f.is_file()) {
                item.set_value("Icon", &glyph_file.display().to_string())?;
            }
            if i == last {
                item.set_value("CommandFlags", &ECF_SEPARATORBEFORE)?;
            }
            let (cmd, _) = item.create_subkey("command")?;
            cmd.set_value("", &format!("\"{exe}\" {args}"))?;
        }
    }
    win::notify_associations_changed();
    Ok(())
}

fn register_uninstaller(exe: &Path) -> io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(uninstall_key())?;
    let exe_s = exe.display().to_string();
    let icon = paths::icon_file();
    let dir_kb: u64 = std::fs::read_dir(paths::install_dir())
        .map(|d| d.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
        .unwrap_or(0)
        / 1024;
    // ffmpeg is downloaded right after this, so include its approximate size.
    let size_kb = (dir_kb + 18_000) as u32;
    key.set_value("DisplayName", &APP)?;
    key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
    key.set_value("Publisher", &format!("{APP} (open source)"))?;
    key.set_value("DisplayIcon", &if icon.is_file() { icon.display().to_string() } else { exe_s.clone() })?;
    key.set_value("InstallLocation", &paths::install_dir().display().to_string())?;
    key.set_value("URLInfoAbout", &env!("CARGO_PKG_REPOSITORY"))?;
    key.set_value("UninstallString", &format!("\"{exe_s}\" uninstall"))?;
    key.set_value("QuietUninstallString", &format!("\"{exe_s}\" uninstall --quiet"))?;
    key.set_value("NoModify", &1u32)?;
    key.set_value("NoRepair", &1u32)?;
    key.set_value("EstimatedSize", &size_kb)?;
    Ok(())
}

/// Removes the registry entries and everything in the install folder. If we're running from it, our
/// own exe stays until [`finish_uninstall`].
pub fn uninstall() {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for ext in EXTENSIONS {
        let _ = hkcu.delete_subkey_all(menu_key(ext));
    }
    let _ = hkcu.delete_subkey_all(uninstall_key());
    win::notify_associations_changed();

    let dir = paths::install_dir();
    if paths::running_from_install_dir() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        }
    } else {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Call right before exiting after [`uninstall`]: our exe is locked while we run, so a hidden
/// command deletes the folder once we're gone.
pub fn finish_uninstall() {
    if !paths::running_from_install_dir() {
        return;
    }
    let dir = paths::install_dir();
    let d = dir.display();
    let _ = Command::new("cmd.exe")
        .raw_arg(format!(
            "/C for /L %i in (1,1,60) do (ping -n 2 127.0.0.1 >NUL & rmdir /S /Q \"{d}\" 2>NUL & if not exist \"{d}\" exit)"
        ))
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Preset;

    #[test]
    fn menu_labels_show_sizes() {
        let cfg = Config {
            default_mb: 20.0,
            presets: vec![Preset { name: "small".into(), mb: 10.0 }, Preset { name: "email".into(), mb: 24.5 }],
            sounds: true,
        };
        let labels: Vec<String> = menu_entries(&cfg).into_iter().map(|e| e.0).collect();
        assert_eq!(labels, ["default (20 MB)", "small (10 MB)", "email (24.5 MB)", "settings"]);
        let glyphs: Vec<Option<Glyph>> = menu_entries(&cfg).into_iter().map(|e| e.2).collect();
        assert_eq!(glyphs, [Some(Glyph::Size(3)), Some(Glyph::Size(1)), Some(Glyph::Size(4)), None]);
    }
}
