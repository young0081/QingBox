//! Explorer selection transport. Windows never hands archive bytes to these handlers.
#![cfg(windows)]
use std::{
    ffi::{OsString, c_void},
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::mpsc::{self, Sender},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL,
            E_POINTER, POINTL,
        },
        System::{Com::*, Ole::*, SystemServices::MODIFIERKEYS_FLAGS},
        UI::Shell::*,
    },
    core::{BOOL, GUID, HRESULT, IUnknown, Interface, PWSTR, Ref, Result, implement},
};
pub mod defaults;
mod modern;
#[path = "../../../src/archive/names.rs"]
mod names;
pub mod shortcuts;

pub fn is_packaged() -> bool {
    use windows::Win32::{
        Foundation::ERROR_INSUFFICIENT_BUFFER, Storage::Packaging::Appx::GetCurrentPackageFullName,
    };
    let mut size = 0;
    // Query the size only. An unpackaged process has no package identity.
    unsafe { GetCurrentPackageFullName(&mut size, None) == ERROR_INSUFFICIENT_BUFFER }
}

pub fn application_id() -> Option<String> {
    use windows::Win32::Storage::Packaging::Appx::GetCurrentApplicationUserModelId;
    let mut buffer = [0u16; 256];
    let mut size = buffer.len() as u32;
    // SAFETY: size is in UTF-16 units and the buffer is live for the whole call.
    unsafe { GetCurrentApplicationUserModelId(&mut size, Some(PWSTR(buffer.as_mut_ptr()))) }
        .ok()
        .ok()?;
    String::from_utf16(buffer.get(..size.checked_sub(1)? as usize)?).ok()
}

/// Use Explorer's file data object. The caller owns the staged file until the modal drag ends.
pub fn drag_file(path: &std::path::Path) -> Result<bool> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetActiveWindow, GetAsyncKeyState, VK_LBUTTON,
    };
    struct OleGuard;
    impl Drop for OleGuard {
        fn drop(&mut self) {
            unsafe { OleUninitialize() }
        }
    }
    // OLE and the object are created and released on the same GUI thread.
    unsafe {
        OleInitialize(None)?;
        let _guard = OleGuard;
        let hwnd = GetActiveWindow();
        if hwnd.is_invalid() || GetAsyncKeyState(i32::from(VK_LBUTTON.0)) >= 0 {
            return Ok(false);
        }
        let data = file_data(path)?;
        let effect = SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY)?;
        Ok(effect == DROPEFFECT_COPY)
    }
}

fn file_data(path: &std::path::Path) -> Result<IDataObject> {
    let name = windows::core::HSTRING::from(path.as_os_str());
    // SAFETY: use owned interfaces in the initialized apartment and a live UTF-16 string.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
        let items: IShellItemArray = SHCreateShellItemArrayFromShellItem(&item)?;
        items.BindToHandler(None, &BHID_DataObject)
    }
}

#[cfg(test)]
#[test]
fn shell_drag_data_round_trip() {
    let path = std::env::current_exe().unwrap();
    // SAFETY: initialize OLE on this test thread and release every object before uninitializing.
    unsafe {
        OleInitialize(None).unwrap();
        {
            let data = file_data(&path).unwrap();
            let array: IShellItemArray = SHCreateShellItemArrayFromDataObject(&data).unwrap();
            let copied = selection(&array).unwrap();
            assert_eq!(copied.len(), 1);
            assert_eq!(
                copied[0].canonicalize().unwrap(),
                path.canonicalize().unwrap()
            );
        }
        OleUninitialize();
    }
}

pub const EXTENSIONS: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "bz2", "xz", "tgz", "tbz", "tbz2", "txz", "jar", "apk", "cbz",
    "zst", "zstd", "tzst", "001", "cab", "iso", "wim", "lzh", "lha", "deb", "rpm", "cpio",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Open,
    Folder,
    Here,
    Create,
    ZipFolder,
    // Offset 5 is already the packaged submenu's COM class.
    Seven = 6,
}

impl Intent {
    // Append new commands so existing COM class identifiers stay stable.
    pub const ALL: [Self; 6] = [
        Self::Open,
        Self::Folder,
        Self::Here,
        Self::Create,
        Self::ZipFolder,
        Self::Seven,
    ];

    pub fn single_item(self) -> bool {
        matches!(self, Self::ZipFolder | Self::Seven)
    }

    pub fn option(self) -> &'static str {
        match self {
            Self::Open => "--open",
            Self::Folder => "--extract-folder",
            Self::Here => "--extract-here",
            Self::Create => "--create",
            Self::ZipFolder => "--zip-folder",
            Self::Seven => "--7z-here",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Open => "用轻匣打开…",
            Self::Folder => "轻匣 · 解压为同名文件夹",
            Self::Here => "轻匣 · 解压到此处",
            Self::Create => "用轻匣压缩…",
            Self::ZipFolder => "轻匣 · 压缩为同名 ZIP",
            Self::Seven => "轻匣 · 压缩为同名 7Z",
        }
    }
    pub fn title_for(self, path: &std::path::Path) -> String {
        let name = match self {
            Self::ZipFolder | Self::Seven => path.file_name().and_then(|n| n.to_str()),
            Self::Folder => names::folder_stem(path),
            _ => None,
        };
        let Some(name) = name.filter(|n| !n.is_empty()) else {
            return self.title().to_owned();
        };
        let mut display: String = name.chars().take(36).collect();
        if display.len() < name.len() {
            display.push('…');
        }
        let display = display.replace('&', "&&");
        match self {
            Self::ZipFolder => format!("压缩为「{display}.zip」"),
            Self::Seven => format!("压缩为「{display}.7z」"),
            _ => format!("解压为「{display}」"),
        }
    }
    pub fn class(self) -> GUID {
        GUID::from_u128(0x6671e3a8_0ad9_48bc_a320_95411b4ab010 + self as u128)
    }
    pub fn guid(self) -> String {
        format!("{{{:?}}}", self.class())
    }
    fn packaged(self) -> GUID {
        GUID::from_u128(0x6671e3a8_0ad9_48bc_a320_95411b4ab020 + self as u128)
    }
}

fn selection(items: &IShellItemArray) -> Result<Vec<PathBuf>> {
    // SAFETY: The caller holds a live Shell array. Each display name is copied before freeing
    // its COM allocation. No pointer is stored in a job or passed to another apartment.
    unsafe {
        let count = items.GetCount()?;
        if count == 0 || count > 100_000 {
            return Err(E_INVALIDARG.into());
        }
        let mut result = Vec::with_capacity(count as usize);
        for i in 0..count {
            let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.0.cast()));
            if !path.is_absolute() {
                return Err(E_INVALIDARG.into());
            }
            result.push(path);
        }
        Ok(result)
    }
}

#[implement(IDropTarget)]
struct Target(Sender<Vec<PathBuf>>);

fn effect(out: *mut DROPEFFECT) -> Result<()> {
    if out.is_null() {
        return Err(E_POINTER.into());
    }
    // SAFETY: COM supplies a writable effect pointer. Never request source deletion.
    unsafe {
        *out = DROPEFFECT_COPY;
    }
    Ok(())
}
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        _: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        effect(out)
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, out: *mut DROPEFFECT) -> Result<()> {
        effect(out)
    }
    fn DragLeave(&self) -> Result<()> {
        Ok(())
    }
    fn Drop(
        &self,
        object: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        out: *mut DROPEFFECT,
    ) -> Result<()> {
        effect(out)?;
        // SAFETY: the data object is borrowed from the current callback and converted in place.
        let items: IShellItemArray = unsafe { SHCreateShellItemArrayFromDataObject(object.ok()?)? };
        let files = selection(&items)?;
        self.0.send(files).map_err(|_| E_FAIL.into())
    }
}

#[implement(IClassFactory)]
struct Factory(Handler);

enum Handler {
    Classic(Sender<Vec<PathBuf>>),
    Group,
    Command(Intent),
}
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: COM requires an initialized out parameter and QueryInterface on the requested IID.
        unsafe {
            *out = std::ptr::null_mut();
        }
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let obj: IExplorerCommand = match &self.0 {
            Handler::Classic(tx) => {
                let obj: IDropTarget = Target(tx.clone()).into();
                return unsafe { obj.query(iid, out).ok() };
            }
            Handler::Command(intent) => modern::Verb(*intent).into(),
            Handler::Group => modern::Group.into(),
        };
        unsafe { obj.query(iid, out).ok() }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Accept one Explorer activation on a dedicated MTA, then close it before initializing the UI.
/// No background server is left behind. Standard shell selection sizes do not depend on argv.
pub fn receive(intent: Intent) -> Result<Vec<PathBuf>> {
    let worker = std::thread::Builder::new()
        .name("shell-selection".into())
        .spawn(move || {
            let (tx, rx) = mpsc::channel();
            let factory: IClassFactory = Factory(Handler::Classic(tx)).into();
            // SAFETY: balance the thread's COM initialization and revoke the registration even
            // when Explorer cancels. The factory holds only a thread-safe sender and an enum.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let registration = CoRegisterClassObject(
                    &intent.class(),
                    &factory,
                    CLSCTX_LOCAL_SERVER,
                    REGCLS_SINGLEUSE,
                );
                let result = registration.and_then(|cookie| {
                    let paths = rx
                        .recv_timeout(Duration::from_secs(20))
                        .map_err(|_| windows_core::Error::from(E_FAIL));
                    let _ = CoRevokeClassObject(cookie);
                    paths
                });
                drop(factory);
                CoUninitialize();
                result
            }
        })
        .map_err(|_| windows_core::Error::from(E_FAIL))?;
    worker
        .join()
        .map_err(|_| windows_core::Error::from(E_FAIL))?
}

/// # Safety
/// Called by the COM runtime with two valid GUIDs and a writable interface pointer.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    id: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if id.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: validated COM parameters with lifetime restricted to this call.
    unsafe {
        *out = std::ptr::null_mut();
        let handler = if *id == modern::GROUP_ID {
            Handler::Group
        } else if let Some(intent) = Intent::ALL.into_iter().find(|i| i.packaged() == *id) {
            Handler::Command(intent)
        } else {
            return CLASS_E_CLASSNOTAVAILABLE;
        };
        let factory: IClassFactory = Factory(handler).into();
        factory.query(iid, out)
    }
}
