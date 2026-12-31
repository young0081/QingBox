//! The packaged DLL runs in a COM surrogate. Locate the executable beside that DLL.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::{os::windows::ffi::OsStrExt, process::Command};
use windows::{
    Win32::{
        Foundation::{HMODULE, S_FALSE, S_OK},
        System::LibraryLoader::*,
    },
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

fn icon() -> Result<PWSTR> {
    let mut exe = executable()?.into_os_string();
    exe.push(",0");
    // SAFETY: SHStrDupW copies the terminated string into COM-owned storage.
    unsafe { SHStrDupW(&HSTRING::from(exe.as_os_str())) }
}

// Explorer's automatic grouping of multiple package verbs can leave the parent
// without an icon. Supply one parent command with an explicit icon and submenu.
pub(super) const GROUP_ID: GUID = GUID::from_u128(0x6671e3a8_0ad9_48bc_a320_95411b4ab025);

#[implement(IExplorerCommand)]
pub(super) struct Group;
impl IExplorerCommand_Impl for Group_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        // SAFETY: return a COM-owned copy of the static menu label.
        unsafe { SHStrDupW(windows::core::w!("轻匣 QingBox")) }
    }
    fn GetIcon(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        icon()
    }
    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }
    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(GROUP_ID)
    }
    fn GetState(&self, _: Ref<IShellItemArray>, _: BOOL) -> Result<u32> {
        Ok(ECS_ENABLED.0 as u32)
    }
    fn Invoke(&self, _: Ref<IShellItemArray>, _: Ref<IBindCtx>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_HASSUBCOMMANDS.0 as u32)
    }
    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Ok(Commands(AtomicUsize::new(0)).into())
    }
}

#[implement(IEnumExplorerCommand)]
struct Commands(AtomicUsize);

impl Commands {
    fn take(&self, count: u32) -> &'static [Intent] {
        let end = |pos: usize| pos.saturating_add(count as usize).min(Intent::ALL.len());
        // Concurrent callers may enumerate one object from different COM threads.
        let start = self
            .0
            .fetch_update(Relaxed, Relaxed, |pos| Some(end(pos)))
            .unwrap();
        &Intent::ALL[start..end(start)]
    }
}

impl IEnumExplorerCommand_Impl for Commands_Impl {
    fn Next(&self, count: u32, out: *mut Option<IExplorerCommand>, fetched: *mut u32) -> HRESULT {
        if (count > 0 && out.is_null()) || (count > 1 && fetched.is_null()) {
            return E_POINTER;
        }
        let commands = self.take(count);
        // SAFETY: COM provides count output slots. Transfer one owned reference
        // per returned command and leave the unused portion of the buffer alone.
        unsafe {
            for (i, &intent) in commands.iter().enumerate() {
                out.add(i).write(Some(Verb(intent).into()));
            }
            if !fetched.is_null() {
                fetched.write(commands.len() as u32);
            }
        }
        if commands.len() == count as usize {
            S_OK
        } else {
            S_FALSE
        }
    }
    fn Skip(&self, count: u32) -> Result<()> {
        if self.take(count).len() == count as usize {
            Ok(())
        } else {
            Err(S_FALSE.into())
        }
    }
    fn Reset(&self) -> Result<()> {
        self.0.store(0, Relaxed);
        Ok(())
    }
    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        Ok(Commands(AtomicUsize::new(self.0.load(Relaxed))).into())
    }
}

#[implement(IExplorerCommand)]
pub(super) struct Verb(pub(super) Intent);
impl IExplorerCommand_Impl for Verb_Impl {
    fn GetTitle(&self, items: Ref<IShellItemArray>) -> Result<PWSTR> {
        let name = if (self.0 == Intent::Folder || self.0.single_item())
            && let Some(items) = items.as_ref()
            // Only resolve a single display name on Explorer's UI thread.
            && matches!(unsafe { items.GetCount() }, Ok(1))
            && let Ok(paths) = selection(items)
            && let [path] = paths.as_slice()
        {
            self.0.title_for(path)
        } else {
            self.0.title().to_owned()
        };
        // SAFETY: SHStrDupW allocates a COM-owned copy of a valid, terminated string.
        unsafe { SHStrDupW(&HSTRING::from(name)) }
    }
    fn GetIcon(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        icon()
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
            if self.0.single_item() {
                use windows::Win32::System::SystemServices::{
                    SFGAO_FILESYSTEM, SFGAO_FOLDER, SFGAO_STREAM,
                };
                // The Shell also exposes ZIPs as folders with the STREAM attribute.
                // SAFETY: borrow the live array only for these two Shell queries.
                return unsafe {
                    matches!(items.GetCount(), Ok(1))
                        && items
                            .GetAttributes(
                                SIATTRIBFLAGS_AND,
                                SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_STREAM,
                            )
                            .is_ok_and(|attrs| match self.0 {
                                Intent::Seven => attrs.contains(SFGAO_FILESYSTEM),
                                _ => attrs == (SFGAO_FOLDER | SFGAO_FILESYSTEM),
                            })
                };
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn group_has_its_own_icon_and_returns_all_commands_in_order() -> Result<()> {
        let group: IExplorerCommand = Group.into();
        // SAFETY: all objects are local; release each returned string with the COM allocator.
        unsafe {
            assert_eq!(group.GetCanonicalName()?, GROUP_ID);
            assert_eq!(group.GetFlags()?, ECF_HASSUBCOMMANDS.0 as u32);
            let title = group.GetTitle(None)?;
            let icon = group.GetIcon(None)?;
            let label = title.to_string().unwrap();
            let location = icon.to_string().unwrap();
            CoTaskMemFree(Some(title.0.cast()));
            CoTaskMemFree(Some(icon.0.cast()));
            assert_eq!(label, "轻匣 QingBox");
            assert_eq!(location, format!("{},0", executable()?.display()));
            let commands = group.EnumSubCommands()?;
            let mut first = [None];
            assert_eq!(commands.Next(&mut first, None), S_OK);
            let copy = commands.Clone()?;
            commands.Reset()?;
            let mut all = [const { None }; Intent::ALL.len() + 1];
            let mut n = 0;
            assert_eq!(commands.Next(&mut all, Some(&mut n)), S_FALSE);
            assert_eq!(n as usize, Intent::ALL.len());
            for (item, expected) in all.iter().zip(Intent::ALL) {
                let command = item.as_ref().unwrap();
                assert_ne!(expected.packaged(), GROUP_ID);
                assert_eq!(command.GetCanonicalName()?, expected.packaged());
                let child_icon = command.GetIcon(None)?;
                let path = child_icon.to_string().unwrap();
                CoTaskMemFree(Some(child_icon.0.cast()));
                assert_eq!(location, path);
            }
            assert_eq!(commands.Next(&mut [None], Some(&mut n)), S_FALSE);
            assert_eq!(n, 0);
            copy.Skip(2)?;
            let mut next = [None];
            assert_eq!(copy.Next(&mut next, None), S_OK);
            assert_eq!(
                next[0].as_ref().unwrap().GetCanonicalName()?,
                Intent::Create.packaged()
            );
        }
        Ok(())
    }

    #[test]
    fn menu_names_match_archive_stems() {
        for (name, stem) in [
            ("项目.1.tar.GZ", "项目.1"),
            ("项目.1.7z.001", "项目.1"),
            ("素材.tar.zip", "素材.tar"),
            ("图 A.rar", "图 A"),
        ] {
            assert_eq!(
                Intent::Folder.title_for(Path::new(name)),
                format!("解压为「{stem}」")
            );
        }
        assert_eq!(
            Intent::ZipFolder.title_for(Path::new("草稿.v3")),
            "压缩为「草稿.v3.zip」"
        );
        assert_eq!(Intent::ZipFolder.option(), "--zip-folder");
        assert_eq!(
            Intent::Seven.title_for(Path::new("项目 & 文档.v3")),
            "压缩为「项目 && 文档.v3.7z」"
        );
        assert_eq!(Intent::Seven.option(), "--7z-here");
        assert_eq!(Intent::Folder.option(), "--extract-folder");
    }

    #[test]
    fn quick_commands_use_the_selected_file_or_directory() -> Result<()> {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        // SAFETY: use Shell interfaces on this apartment only, release before OleUninitialize.
        unsafe {
            OleInitialize(None)?;
            let result = (|| -> Result<()> {
                let verb: IExplorerCommand = Verb(Intent::ZipFolder).into();
                let folder: IShellItemArray =
                    SHCreateShellItemArrayFromDataObject(&file_data(dir)?)?;
                let file: IShellItemArray =
                    SHCreateShellItemArrayFromDataObject(&file_data(&exe)?)?;
                assert_eq!(verb.GetState(&folder, false)?, ECS_ENABLED.0 as u32);
                assert_eq!(verb.GetState(&file, false)?, ECS_HIDDEN.0 as u32);
                let title = verb.GetTitle(&folder)?;
                let value = title.to_string().unwrap();
                CoTaskMemFree(Some(title.0.cast()));
                assert_eq!(value, Intent::ZipFolder.title_for(dir));
                let seven: IExplorerCommand = Verb(Intent::Seven).into();
                for (items, path) in [(&folder, dir), (&file, exe.as_path())] {
                    assert_eq!(seven.GetState(items, false)?, ECS_ENABLED.0 as u32);
                    let title = seven.GetTitle(items)?;
                    let value = title.to_string().unwrap();
                    CoTaskMemFree(Some(title.0.cast()));
                    assert_eq!(value, Intent::Seven.title_for(path));
                }
                assert_eq!(seven.GetState(None, false)?, ECS_HIDDEN.0 as u32);
                Ok(())
            })();
            OleUninitialize();
            result
        }
    }
}
