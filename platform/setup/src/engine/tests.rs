use super::*;
use std::io::Write;

struct Fixture {
    scope: Scope,
    key: String,
    _tmp: tempfile::TempDir,
    options: Options,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        HKCU.delete_subkey_all(&self.key).unwrap();
    }
}
impl Fixture {
    fn new() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let key = format!(
            r"Software\QingBoxSetupTest-{}-{}",
            std::process::id(),
            tmp.path().file_name().unwrap().to_string_lossy()
        );
        let (software, created) = HKCU.create_subkey(&key)?;
        assert_eq!(created, REG_CREATED_NEW_KEY);
        software.create_subkey("Classes")?;
        let programs = tmp.path().join("Programs");
        let desktop = tmp.path().join("Desktop");
        fs::create_dir(&programs)?;
        fs::create_dir(&desktop)?;
        let dir = tmp.path().join("资料 & John's").join("QingBox");
        Ok(Self {
            scope: Scope {
                software,
                programs,
                desktop,
                system: false,
            },
            key,
            _tmp: tmp,
            options: Options {
                dir,
                modern: false,
                classic: true,
                desktop: true,
            },
        })
    }
    fn add(&self) -> Result<Summary> {
        let bytes = payload()?;
        install(
            &self.scope,
            &self.options,
            &bytes,
            &digest(&bytes),
            &|_, _| {},
        )
    }
    fn remove(&self) -> Result<Summary> {
        uninstall(&self.scope, &self.options.dir, &|_, _| {})
    }
}
fn payload() -> Result<Vec<u8>> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for file in FILES {
        writer.start_file(*file, zip::write::SimpleFileOptions::default())?;
        writer.write_all(file.as_bytes())?;
    }
    Ok(writer.finish()?.into_inner())
}

#[test]
fn install_uninstall_reinstall_in_isolation() -> Result<()> {
    let f = Fixture::new()?;
    let dir = &f.options.dir;
    for _ in 0..2 {
        let summary = f.add()?;
        assert!(
            summary.classic && summary.notes.is_empty(),
            "{:?}",
            summary.notes
        );
        assert_eq!(f.scope.installed()?.as_ref(), Some(dir));
        assert!(f.add().is_err());
        let arp = f.scope.owned()?.unwrap();
        assert_eq!(
            arp.get_value::<String, _>("UninstallString")?,
            format!("\"{}\"", dir.join(UNINSTALL).display())
        );
        for name in FILES {
            assert_eq!(fs::read(dir.join(name))?, name.as_bytes());
        }
        for (path, _) in f.scope.links() {
            assert!(path.exists());
        }
        let state = || {
            explorer::apply_feature(
                &f.scope.classes()?,
                &dir.join(APP),
                Action::Inspect,
                Feature::Menu,
            )
        };
        assert_eq!(state()?, Status::Enabled);
        assert!(f.remove()?.notes.is_empty());
        assert!(f.scope.installed()?.is_none() && !dir.exists());
        assert_eq!(state()?, Status::Disabled);
        for (path, _) in f.scope.links() {
            assert!(!path.exists());
        }
    }
    Ok(())
}

#[test]
fn keep_unrelated_documents_changed_files_and_shortcuts() -> Result<()> {
    let f = Fixture::new()?;
    let path = f.scope.desktop.join(SHORTCUT);
    fs::write(&path, b"existing")?;
    assert_eq!(f.add()?.notes.len(), 1);
    let dir = &f.options.dir;
    fs::write(dir.join("my archive.zip"), b"user")?;
    fs::write(dir.join("使用说明.txt"), b"changed")?;
    fs::write(dir.join("Notices/sources/my-notes"), b"keep")?;
    fs::write(f.scope.programs.join(SHORTCUT), b"another shortcut")?;
    assert_eq!(f.remove()?.notes.len(), 1);
    assert_eq!(fs::read(path)?, b"existing");
    assert_eq!(fs::read(dir.join("my archive.zip"))?, b"user");
    assert_eq!(fs::read(dir.join("使用说明.txt"))?, b"changed");
    assert_eq!(fs::read(dir.join("Notices/sources/my-notes"))?, b"keep");
    assert_eq!(
        fs::read(f.scope.programs.join(SHORTCUT))?,
        b"another shortcut"
    );
    assert!(!dir.join(APP).exists());
    Ok(())
}

#[test]
fn corrupt_package_and_existing_directory_never_overwrite() -> Result<()> {
    let f = Fixture::new()?;
    let dir = &f.options.dir;
    let mut bytes = payload()?;
    let sha = digest(&bytes);
    bytes[3] ^= 1;
    assert!(install(&f.scope, &f.options, &bytes, &sha, &|_, _| {}).is_err());
    assert!(!dir.exists() && f.scope.installed()?.is_none());
    fs::create_dir(dir)?;
    fs::write(dir.join(APP), b"keep")?;
    assert!(f.add().is_err());
    assert_eq!(fs::read(dir.join(APP))?, b"keep");
    assert!(f.scope.installed()?.is_none());
    Ok(())
}

#[test]
fn foreign_registration_and_relocated_classic_menu_stay_intact() -> Result<()> {
    let f = Fixture::new()?;
    let reg = f.scope.software.create_subkey(REG)?.0;
    reg.set_value("DisplayName", &"different app")?;
    assert!(f.add().is_err());
    assert_eq!(reg.get_value::<String, _>("DisplayName")?, "different app");
    drop(reg);
    f.scope.software.delete_subkey(REG)?;
    f.add()?;
    let other = Path::new(r"D:\Portable\QingBox.exe");
    let cls = f.scope.classes()?;
    explorer::apply_feature(&cls, other, Action::Enable, Feature::Menu)?;
    f.remove()?;
    assert_eq!(
        explorer::apply_feature(&cls, other, Action::Inspect, Feature::Menu)?,
        Status::Enabled
    );
    Ok(())
}
#[test]
fn locked_file_keeps_removal_retryable() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new()?;
    f.add()?;
    let lock = File::options()
        .read(true)
        .share_mode(0)
        .open(f.options.dir.join("qingbox-cli.exe"))?;
    assert!(f.remove().is_err());
    assert!(f.scope.owned()?.is_some() && f.options.dir.join(APP).exists());
    drop(lock);
    f.remove()?;
    assert!(!f.options.dir.exists());
    Ok(())
}
#[test]
fn cleanup_after_wizard_exit_only_removes_matching_uninstaller() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("QingBox");
    fs::create_dir(&dir)?;
    let exe = dir.join(UNINSTALL);
    fs::write(&exe, b"uninstaller")?;
    fs::write(dir.join("keep.zip"), b"user")?;
    // Keep a handle to the exited child so Windows cannot reuse its process ID.
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()?;
    assert!(child.wait()?.success());
    let ps = qingbox_windows::windows_directory()
        .context("找不到 Windows 目录")?
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    for (contents, expected) in [(b"other".as_slice(), false), (b"uninstaller", true)] {
        let result = Command::new(&ps)
            .env("QINGBOX_SOURCE", &exe)
            .env("QINGBOX_HASH", digest(contents))
            .env("QINGBOX_PID", child.id().to_string())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("../finish.ps1"),
            ])
            .output()?;
        assert_eq!(result.status.success(), expected, "{result:?}");
        assert_eq!(exe.exists(), !expected);
        assert_eq!(fs::read(dir.join("keep.zip"))?, b"user");
    }
    Ok(())
}

#[test]
fn unknown_paths_blocked() {
    for bad in [
        r"C:\",
        r".\QingBox",
        r"C:\Users",
        r"C:\any\..\QingBox",
        r"\\remote\share\QingBox",
        r"C:\%temp%\QingBox",
    ] {
        assert!(verify_path(Path::new(bad)).is_err());
    }
}
