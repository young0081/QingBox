//! Safe current-user folder lookup and shortcut creation for the setup worker.
use super::*;
use std::path::Path;
use windows::core::HSTRING;

fn folder(id: &GUID) -> Result<PathBuf> {
    // SAFETY: SHGetKnownFolderPath gives the caller an allocated, terminated path.
    // Copy all UTF-16 units before freeing the task allocator's buffer.
    unsafe {
        let name = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path)
    }
}
pub fn programs() -> Result<PathBuf> {
    folder(&FOLDERID_Programs)
}
pub fn desktop() -> Result<PathBuf> {
    folder(&FOLDERID_Desktop)
}
pub fn local_data() -> Result<PathBuf> {
    folder(&FOLDERID_LocalAppData)
}

/// Call on the dedicated worker. The output is a new private staging file.
pub fn shortcut(target: &Path, file: &Path) -> Result<()> {
    // SAFETY: all interfaces and UTF-16 inputs live until Save returns. The
    // closure drops COM objects before uninitialization even on an error.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(target.as_os_str()))?;
            if let Some(dir) = target.parent() {
                link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
            }
            link.SetDescription(&HSTRING::from("轻匣 · 压缩与解压"))?;
            let persist: IPersistFile = link.cast()?;
            persist.Save(&HSTRING::from(file.as_os_str()), true)
        })();
        CoUninitialize();
        result
    }
}
