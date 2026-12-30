//! The packaged DLL runs in a COM surrogate. Locate the executable beside that DLL.
use super::*;
use std::{os::windows::ffi::OsStrExt, process::Command};
use windows::{
    Win32::{Foundation::HMODULE, System::LibraryLoader::*},
    core::{HSTRING, PCWSTR},
};

fn executable() -> Result<PathBuf> {
    let mut module = HMODULE::default();
    let mut buf = vec![0; 32768];
    // SAFETY: FROM_ADDRESS treats the address as a code pointer. No new loader reference
    // is acquired and the current module remains loaded while this function runs.
    let len = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(executable as *const () as *const u16),
            &mut module,
        )?;
        GetModuleFileNameW(Some(module), &mut buf) as usize
    };
    if len == 0 || len >= buf.len() {
        return Err(E_FAIL.into());
    }
    Ok(PathBuf::from(OsString::from_wide(&buf[..len])).with_file_name("QingBox.exe"))
}

#[implement(IExplorerCommand)]
pub(super) struct Verb(pub(super) Intent);
impl IExplorerCommand_Impl for Verb_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        // SAFETY: SHStrDupW allocates a COM-owned copy of a valid, terminated string.
        unsafe { SHStrDupW(&HSTRING::from(self.0.title())) }
    }
    fn GetIcon(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        let mut exe = executable()?.into_os_string();
        exe.push(",0");
        unsafe { SHStrDupW(&HSTRING::from(exe.as_os_str())) }
    }
    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }
    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(self.0.packaged())
    }
    fn GetState(&self, items: Ref<IShellItemArray>, _: BOOL) -> Result<u32> {
        if self.0 == Intent::Create {
            return Ok(ECS_ENABLED.0 as u32);
        }
        let visible = items.as_ref().is_some_and(|items| {
            selection(items).is_ok_and(|paths| {
                paths.iter().all(|p| {
                    p.extension()
                        .is_some_and(|ext| EXTENSIONS.iter().any(|x| ext.eq_ignore_ascii_case(x)))
                })
            })
        });
        Ok(if visible { ECS_ENABLED } else { ECS_HIDDEN }.0 as u32)
    }
    fn Invoke(&self, items: Ref<IShellItemArray>, _: Ref<IBindCtx>) -> Result<()> {
        let files = selection(items.ok()?)?;
        let exe = executable()?;
        let length = files
            .iter()
            .chain(std::iter::once(&exe))
            .map(|s| s.as_os_str().encode_wide().count() + 3)
            .sum::<usize>();
        if length > 32700 {
            return Err(E_INVALIDARG.into());
        }
        Command::new(exe)
            .arg(self.0.option())
            .args(files)
            .spawn()
            .map_err(|_| windows_core::Error::from(E_FAIL))?;
        Ok(())
    }
    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }
    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}
