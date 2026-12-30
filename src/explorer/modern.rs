use super::{Action, Status};
use anyhow::{Context, Result, bail};
use std::{os::windows::process::CommandExt, path::Path, process::Command};

/// Only use the Windows-provided PowerShell 5.1 host with its inbox Appx module.
/// The script is embedded, paths never become script arguments from the caller.
pub fn run(dir: &Path, action: Action) -> Result<Status> {
    let ps = qingbox_windows::windows_directory()
        .context("无法找到 Windows 系统目录")?
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let output = Command::new(&ps)
        .env(
            "PSModulePath",
            ps.parent().context("无法定位系统模块")?.join("Modules"),
        )
        .current_dir(ps.parent().context("缺少系统目录")?)
        .env("QINGBOX_MENU_DIR", dir)
        .env(
            "QINGBOX_MENU_OP",
            match action {
                Action::Enable => "Enable",
                Action::Remove => "Remove",
                Action::Inspect => "Inspect",
            },
        )
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("modern.ps1"),
        ])
        .creation_flags(0x0800_0000)
        .output()
        .context("无法调用 Windows 应用包服务")?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        bail!("{}", message.trim().chars().take(320).collect::<String>());
    }
    match String::from_utf8_lossy(&output.stdout).trim() {
        "enabled" => Ok(Status::Enabled),
        "disabled" => Ok(Status::Disabled),
        "outdated" => Ok(Status::Outdated),
        _ => bail!("无法确认 Windows 11 菜单状态"),
    }
}
