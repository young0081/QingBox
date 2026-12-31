//! Windows 系统调用边界。不保存窗口句柄，不进入文件处理路径。
#![cfg(windows)]

pub fn default_apps(page: Option<&str>) -> bool {
    use windows_sys::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::w,
    };
    let open = |uri: &str| {
        let wide: Vec<_> = uri.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the NUL-terminated URI stays live until ShellExecuteW returns.
        let result = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                w!("open"),
                wide.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        result as isize > 32
    };
    match page {
        Some(uri) => uri.starts_with("ms-settings:defaultapps?") && open(uri),
        None => open("ms-settings:defaultapps"),
    }
}

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{mem::size_of_val, ptr};

/// Snapshot for sizing the compression pool. Respect both free RAM and commit.
pub fn available_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: status is writable and its length identifies the structure version.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0)
        .then_some(status.ullAvailPhys.min(status.ullAvailPageFile))
}

/// Move one staged object on the same volume, never replacing an existing target.
pub fn publish(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |path: &std::path::Path| -> std::io::Result<Vec<u16>> {
        let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        name.push(0);
        Ok(name)
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both paths own NUL-terminated buffers for the duration of MoveFileW.
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(from.as_ptr(), to.as_ptr()) }
        == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
use windows_sys::Win32::{
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DwmSetWindowAttribute,
    },
    UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
};

/// 创建主窗口后调用一次。旧系统不支持时保留原无边框窗口。
pub fn round_corners(window: &impl HasWindowHandle) {
    configure_frame(window, true);
}

/// Fixed-size dialogs have no maximize button or Snap hit area.
pub fn round_dialog(window: &impl HasWindowHandle) {
    configure_frame(window, false);
}

fn configure_frame(window: &impl HasWindowHandle, snap: bool) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    // SAFETY: the callback is static and carries no borrowed data. It removes itself
    // on WM_NCDESTROY, including when the app window is torn down during startup.
    if snap {
        unsafe {
            windows_sys::Win32::UI::Shell::SetWindowSubclass(
                win32.hwnd.get() as _,
                Some(caption_hit),
                1,
                0,
            );
        }
    }
    for (attribute, value) in [
        (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32),
        (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
    ] {
        // SAFETY: 在创建窗口的线程内借用 HWND。两个属性都读取一个 32 位值，
        // 指针和借用的句柄在同步调用期间有效。系统拒绝首个属性时停止设置。
        let result = unsafe {
            DwmSetWindowAttribute(
                win32.hwnd.get() as _,
                attribute as u32,
                ptr::from_ref(&value).cast(),
                size_of_val(&value) as u32,
            )
        };
        if result < 0 {
            return;
        }
    }
}

/// Report the drawn maximize button to Windows 11 for Snap Layouts.
/// Screen coordinates in WM_NCHITTEST are signed, including monitors left of the primary.
unsafe extern "system" fn caption_hit(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    _: usize,
) -> isize {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{DefSubclassProc, RemoveWindowSubclass},
            WindowsAndMessaging::*,
        },
    };
    // SAFETY: the system invokes this on the window thread with a live HWND.
    unsafe {
        if msg == WM_NCHITTEST {
            let mut rect = RECT::default();
            let dpi = GetDpiForWindow(hwnd);
            if dpi > 0 && GetWindowRect(hwnd, &mut rect) != 0 {
                let x = i32::from(l as i16);
                let y = i32::from((l >> 16) as i16);
                let right = (rect.right - x) as f64 * 96. / dpi as f64;
                let top = (y - rect.top) as f64 * 96. / dpi as f64;
                let inset = if IsZoomed(hwnd) != 0 { 0. } else { 5. };
                if right > 46. && right <= 92. && (inset..40.).contains(&top) {
                    return HTMAXBUTTON as isize;
                }
            }
        } else if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(caption_hit), id);
        } else if msg == WM_NCLBUTTONDOWN && w == HTMAXBUTTON as usize {
            // Let Windows own capture and the maximize/restore action for non-client clicks.
            return DefWindowProcW(hwnd, msg, w, l);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

/// 注册表事务成功提交后，让 Explorer 重新读取菜单。
pub fn refresh_shell() {
    // SAFETY: SHCNE_ASSOCCHANGED 要求 SHCNF_IDLIST 及两个空参数。
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            ptr::null(),
            ptr::null(),
        );
    }
}

pub fn windows_directory() -> Option<std::path::PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let mut path = [0u16; 1024];
    // SAFETY: check the actual element count before converting the returned directory.
    let n = unsafe {
        windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW(
            path.as_mut_ptr(),
            path.len() as u32,
        )
    } as usize;
    if n == 0 || n >= path.len() {
        return None;
    }
    Some(std::path::PathBuf::from(OsString::from_wide(&path[..n])))
}

/// Use the system installation, never an executable from an archive or working directory.
pub fn show_folder(path: &std::path::Path) -> std::io::Result<()> {
    if !path.is_dir() {
        return Err(std::io::Error::other("目录已移动或不存在"));
    }
    let explorer = windows_directory()
        .ok_or_else(|| std::io::Error::other("无法定位资源管理器"))?
        .join("explorer.exe");
    std::process::Command::new(explorer)
        .arg(std::path::absolute(path)?)
        .spawn()?;
    Ok(())
}

/// Map an installed system font lazily instead of loading the full 19 MiB collection.
/// The process-wide slot keeps the read-only mapping and the write-denying file open.
pub fn system_font() -> Option<&'static [u8]> {
    use std::{
        fs::{File, OpenOptions},
        os::windows::fs::OpenOptionsExt,
        sync::OnceLock,
    };
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    static FONT: OnceLock<Option<(File, memmap2::Mmap)>> = OnceLock::new();
    FONT.get_or_init(|| {
        let fonts = windows_directory()?.join("Fonts");
        for name in [
            "msyh.ttc",
            "Deng.ttf",
            "simhei.ttf",
            "simsun.ttc",
            "msjh.ttc",
        ] {
            let Ok(file) = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .open(fonts.join(name))
            else {
                continue;
            };
            // SAFETY: only fixed files under the OS-managed Fonts directory are mapped.
            // Deny writers for the entire mapping lifetime. An update can replace the
            // directory entry but the original file object remains pinned and unchanged.
            if let Ok(map) = unsafe { memmap2::Mmap::map(&file) } {
                return Some((file, map));
            }
        }
        None
    })
    .as_ref()
    .map(|(_, map)| &map[..])
}

/// Identify a directory without following a junction at the final path component.
pub fn directory_id(path: &std::path::Path) -> std::io::Result<String> {
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::*;
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the directory handle remains open until the call has populated info.
    if unsafe { GetFileInformationByHandle(dir.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
        != FILE_ATTRIBUTE_DIRECTORY
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
    {
        return Err(std::io::Error::other("不能识别暂存目录"));
    }
    Ok(format!(
        "{:08x}-{:08x}{:08x}-{:08x}{:08x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}
