//! Locates and launches Adobe Animate for the CEP background agent.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug)]
pub enum LaunchOutcome {
    AlreadyRunning,
    Launched(PathBuf),
}

/// True when a process named Animate.exe is currently running.
pub fn is_running() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(output) = Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq Animate.exe", "/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            return String::from_utf8_lossy(&output.stdout)
                .to_ascii_lowercase()
                .contains("animate.exe");
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Finds Animate.exe from an explicit path, the App Paths registry entries, common Adobe
/// folders, or a shallow scan of fixed drives.
pub fn find_executable(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured.filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    from_registry()
        .or_else(from_common_folders)
        .or_else(from_drive_scan)
}

pub enum PanelStatus {
    Installed,
    Outdated,
    Missing,
}

pub fn panel_status() -> PanelStatus {
    let Some(root) = std::env::var_os("APPDATA").map(PathBuf::from) else {
        return PanelStatus::Missing;
    };
    let extension = root
        .join("Adobe")
        .join("CEP")
        .join("extensions")
        .join("com.sequencefx.animate.panel");
    if !extension.join("CSXS").join("manifest.xml").is_file() {
        return PanelStatus::Missing;
    }
    if extension.join("starter.html").is_file() {
        PanelStatus::Installed
    } else {
        PanelStatus::Outdated
    }
}

pub fn launch(configured: Option<&Path>) -> Result<LaunchOutcome, String> {
    if is_running() {
        return Ok(LaunchOutcome::AlreadyRunning);
    }
    let executable = find_executable(configured).ok_or_else(|| {
        "未找到 Adobe Animate（Animate.exe），请在设置 › Animate 联动中手动选择程序路径。"
            .to_string()
    })?;
    let mut command = Command::new(&executable);
    if let Some(directory) = executable.parent() {
        command.current_dir(directory);
    }
    command.spawn().map_err(|error| {
        format!(
            "无法启动 Adobe Animate（{}）：{error}",
            executable.display()
        )
    })?;
    Ok(LaunchOutcome::Launched(executable))
}

fn from_registry() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let keys = [
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\Animate.exe",
            r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths\Animate.exe",
            r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\Animate.exe",
        ];
        for key in keys {
            let Ok(output) = Command::new("reg")
                .args(["query", key, "/s"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            else {
                continue;
            };
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                for marker in ["REG_EXPAND_SZ", "REG_SZ"] {
                    let Some(position) = line.find(marker) else {
                        continue;
                    };
                    let value = line[position + marker.len()..].trim().trim_matches('"');
                    if value.is_empty() {
                        continue;
                    }
                    let path = PathBuf::from(value);
                    if path
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
                        && path.is_file()
                    {
                        return Some(path);
                    }
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn from_common_folders() -> Option<PathBuf> {
    let roots = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"];
    for root in roots {
        let Some(base) = std::env::var_os(root).map(PathBuf::from) else {
            continue;
        };
        if let Some(found) = find_in_adobe_dir(&base.join("Adobe")) {
            return Some(found);
        }
    }
    None
}

fn find_in_adobe_dir(adobe: &Path) -> Option<PathBuf> {
    let direct = adobe.join("Animate.exe");
    if direct.is_file() {
        return Some(direct);
    }
    let entries = fs::read_dir(adobe).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.contains("animate") {
            let executable = path.join("Animate.exe");
            if executable.is_file() {
                return Some(executable);
            }
        }
    }
    None
}

fn from_drive_scan() -> Option<PathBuf> {
    for letter in b'C'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", letter as char));
        if !root.is_dir() {
            continue;
        }
        for prefix in [
            "Program Files\\Adobe",
            "Program Files (x86)\\Adobe",
            "Adobe",
        ] {
            if let Some(found) = find_in_adobe_dir(&root.join(prefix)) {
                return Some(found);
            }
        }
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let looks_relevant =
                name.contains("adobe") || name.contains("animate") || name.starts_with("an");
            if !looks_relevant {
                continue;
            }
            let direct = path.join("Animate.exe");
            if direct.is_file() {
                return Some(direct);
            }
            if let Some(found) = find_in_adobe_dir(&path) {
                return Some(found);
            }
            let Ok(children) = fs::read_dir(&path) else {
                continue;
            };
            for child in children.flatten() {
                let child_path = child.path();
                if child_path.is_dir() {
                    let executable = child_path.join("Animate.exe");
                    if executable.is_file() {
                        return Some(executable);
                    }
                }
            }
        }
    }
    None
}
