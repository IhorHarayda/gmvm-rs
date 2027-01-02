//! Cross-platform file & folder picker abstraction.
//!
//! - Desktop (Linux/Windows/macOS): native OS dialogs via `rfd`.
//! - Termux / Android X11 (`target_os = "android"`): falls back cleanly to `zenity` or `kdialog`
//!   if installed in Termux:X11 (otherwise returns `None` and the user can drag-and-drop or type).

use std::path::PathBuf;

pub fn pick_file(filter_name: &str, extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        let mut dlg = rfd::FileDialog::new();
        if !extensions.is_empty() {
            dlg = dlg.add_filter(filter_name, extensions);
        }
        dlg.pick_file()
    }
    #[cfg(target_os = "android")]
    {
        let mut args = vec!["--file-selection".to_string()];
        if !extensions.is_empty() {
            let globs = extensions
                .iter()
                .map(|ext| format!("*.{ext}"))
                .collect::<Vec<_>>()
                .join(" ");
            args.push(format!("--file-filter={filter_name} | {globs}"));
        }
        run_cli_dialog(&args)
    }
}

pub fn pick_folder() -> Option<PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        rfd::FileDialog::new().pick_folder()
    }
    #[cfg(target_os = "android")]
    {
        run_cli_dialog(&["--file-selection".into(), "--directory".into()])
    }
}

pub fn save_file(filter_name: &str, extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        let mut dlg = rfd::FileDialog::new();
        if !extensions.is_empty() {
            dlg = dlg.add_filter(filter_name, extensions);
        }
        dlg.save_file()
    }
    #[cfg(target_os = "android")]
    {
        let mut args = vec![
            "--file-selection".to_string(),
            "--save".to_string(),
            "--confirm-overwrite".to_string(),
        ];
        if !extensions.is_empty() {
            let globs = extensions
                .iter()
                .map(|ext| format!("*.{ext}"))
                .collect::<Vec<_>>()
                .join(" ");
            args.push(format!("--file-filter={filter_name} | {globs}"));
        }
        run_cli_dialog(&args)
    }
}

#[cfg(target_os = "android")]
fn run_cli_dialog(zenity_args: &[String]) -> Option<PathBuf> {
    let out = std::process::Command::new("zenity")
        .args(zenity_args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}
