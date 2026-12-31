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
                fallback: None,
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
    make_payload(b"")
}

fn make_payload(prefix: &[u8]) -> Result<Vec<u8>> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for file in FILES {
        writer.start_file(*file, zip::write::SimpleFileOptions::default())?;
        writer.write_all(prefix)?;
        writer.write_all(file.as_bytes())?;
    }
    Ok(writer.finish()?.into_inner())
}

impl Fixture {
    fn set_version(&self, version: &str) -> Result<()> {
        self.scope
            .software
            .open_subkey_with_flags(REG, KEY_WRITE)?
            .set_value("DisplayVersion", &version)?;
        Ok(())
    }
    fn upgrade(&self, progress: Progress<'_>) -> Result<Summary> {
        let bytes = make_payload(b"new-")?;
        update(
            &self.scope,
            &self.options.dir,
            "1.0.1",
            &bytes,
            &digest(&bytes),
            progress,
        )
    }
}

#[test]
#[ignore = "requires QINGBOX_PREVIOUS_PAYLOAD, QINGBOX_PREVIOUS_VERSION and the built setup payload"]
fn upgrade_packaged_files_in_isolation() -> Result<()> {
    let f = Fixture::new()?;
    let previous = std::env::var("QINGBOX_PREVIOUS_VERSION")?;
    let original = fs::read(std::env::var("QINGBOX_PREVIOUS_PAYLOAD")?)?;
    let current = fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/setup-payload.zip"
    ))?;
    let dir = &f.options.dir;
    install(
        &f.scope,
        &f.options,
        &original,
        &digest(&original),
        &|_, _| {},
    )?;
    f.set_version(&previous)?;
    // Simulate an older menu registration without the new quick action.
    for class in ["*", "Directory"] {
        f.scope
            .software
            .delete_subkey_all(format!(r"Classes\{class}\shell\QingBox.Seven"))?;
    }
    let keep = dir.join("保留.zip");
    fs::write(&keep, b"keep")?;
    let summary = update(
        &f.scope,
        dir,
        &previous,
        &current,
        &digest(&current),
        &|_, _| {},
    )?;
    assert!(summary.classic && summary.notes.is_empty());
    for class in ["*", "Directory"] {
        let command = format!(r"Classes\{class}\shell\QingBox.Seven\command");
        let value: String = f.scope.software.open_subkey(command)?.get_value("")?;
        assert!(value.ends_with(r#" --7z-here "%1""#));
    }
    assert_eq!(f.scope.update_from()?, None);
    let key = f.scope.owned()?.unwrap();
    assert_eq!(key.get_value::<String, _>("DisplayVersion")?, VERSION);
    let mut archive = zip::ZipArchive::new(Cursor::new(current))?;
    for name in FILES {
        let mut expected = Vec::new();
        archive.by_name(name)?.read_to_end(&mut expected)?;
        assert_eq!(file_hash(&dir.join(name))?, digest(&expected), "{name}");
        assert_eq!(
            key.get_value::<String, _>(format!("Hash.{name}"))?,
            digest(&expected),
            "{name}"
        );
    }
    drop(key);
    assert!(f.remove()?.notes.is_empty());
    assert_eq!(fs::read(keep)?, b"keep");
    assert_eq!(fs::read_dir(dir)?.count(), 1);
    Ok(())
}

#[test]
fn update_from_public_release_to_preview() -> Result<()> {
    let f = Fixture::new()?;
    f.add()?;
    let previous = "1.0.2";
    f.set_version(previous)?;
    assert_eq!(f.scope.update_from()?.as_deref(), Some(previous));
    let bytes = make_payload(b"updated-")?;
    update(
        &f.scope,
        &f.options.dir,
        previous,
        &bytes,
        &digest(&bytes),
        &|_, _| {},
    )?;
    assert_eq!(f.scope.update_from()?, None);
    assert_eq!(fs::read(f.options.dir.join(APP))?, b"updated-QingBox.exe");
    f.set_version(&format!("{VERSION}+local"))?;
    assert_eq!(f.scope.update_from()?, None);
    if !env!("CARGO_PKG_VERSION_PRE").is_empty() {
        f.set_version(VERSION.split_once('-').unwrap().0)?;
        assert_eq!(f.scope.update_from()?, None);
    }
    Ok(())
}

#[test]
fn renumber_only_recognizes_original_builds_and_rechecks_files() -> Result<()> {
    let f = Fixture::new()?;
    f.add()?;
    let key = f.scope.software.open_subkey_with_flags(REG, KEY_WRITE)?;
    let hash_name = format!("Hash.{APP}");
    let major = env!("CARGO_PKG_VERSION_MAJOR");
    let minor = env!("CARGO_PKG_VERSION_MINOR");
    let patch = env!("CARGO_PKG_VERSION_PATCH").parse::<u32>()?;
    let next = format!("{major}.{minor}.{}", patch + 1);
    let bytes = make_payload(b"replacement-")?;
    let attempt = |v| {
        update(
            &f.scope,
            &f.options.dir,
            v,
            &bytes,
            &digest(&bytes),
            &|_, _| {},
        )
    };
    for v in [VERSION, &next, "99.0.0"] {
        f.set_version(v)?;
        assert_eq!(f.scope.update_from()?, None);
        assert!(attempt(v).is_err());
    }
    f.set_version("1.1.bad")?;
    assert!(f.scope.update_from().is_err());
    // Once the 1.0 branch ends these builds will follow ordinary version ordering.
    if !VERSION.starts_with("1.0.") {
        return Ok(());
    }
    for (v, hash) in update::LEGACY_BUILDS {
        f.set_version(v)?;
        key.set_value(&hash_name, &digest(APP.as_bytes()))?;
        assert_eq!(f.scope.update_from()?, None);
        assert!(attempt(v).is_err());
        key.set_value(&hash_name, &hash)?;
        assert_eq!(f.scope.update_from()?.as_deref(), Some(v));
        // The fixture has a different executable even though the registry now matches.
        assert!(attempt(v).is_err());
        assert_eq!(fs::read(f.options.dir.join(APP))?, APP.as_bytes());
    }
    Ok(())
}

#[test]
fn update_preserves_files_and_options_and_uninstalls_cleanly() -> Result<()> {
    for classic in [true, false] {
        let mut f = Fixture::new()?;
        f.options.classic = classic;
        f.add()?;
        let dir = &f.options.dir;
        let keep = dir.join("保留的文件.zip");
        fs::write(&keep, b"unchanged")?;
        let old_links = f.scope.links().map(|(p, _)| file_hash(&p).unwrap());
        assert_eq!(f.scope.update_from()?, None);
        f.set_version("1.10.0")?;
        assert_eq!(f.scope.update_from()?, None);
        assert!(f.upgrade(&|_, _| {}).is_err());
        f.set_version("1.0.1")?;
        if classic {
            f.scope
                .software
                .delete_subkey_all(r"Classes\Directory\shell\QingBox.ZipFolder")?;
            for class in ["*", "Directory"] {
                f.scope
                    .software
                    .delete_subkey_all(format!(r"Classes\{class}\shell\QingBox.Seven"))?;
            }
        }
        assert_eq!(f.scope.update_from()?.as_deref(), Some("1.0.1"));
        let info = f.upgrade(&|_, _| {})?;
        assert_eq!(info.classic, classic);
        for class in ["*", "Directory"] {
            let command = format!(r"Classes\{class}\shell\QingBox.Seven\command");
            assert_eq!(f.scope.software.open_subkey(command).is_ok(), classic);
        }
        assert!(info.notes.is_empty(), "{:?}", info.notes);
        assert_eq!(
            f.scope.links().map(|(p, _)| file_hash(&p).unwrap()),
            old_links
        );
        assert_eq!(
            f.scope
                .owned()?
                .unwrap()
                .get_value::<String, _>("DisplayVersion")?,
            VERSION
        );
        for file in FILES {
            assert_eq!(fs::read(dir.join(file))?, format!("new-{file}").as_bytes());
        }
        assert!(f.upgrade(&|_, _| {}).is_err());
        assert!(f.remove()?.notes.is_empty());
        assert_eq!(fs::read(&keep)?, b"unchanged");
        assert!(!dir.join(APP).exists());
    }
    Ok(())
}

#[test]
fn update_rolls_back_on_late_conflict_and_preserves_the_changed_file() -> Result<()> {
    use std::cell::Cell;
    let f = Fixture::new()?;
    f.add()?;
    f.set_version("1.0.1")?;
    let dir = &f.options.dir;
    let changed = Cell::new(false);
    let late = dir.join(FILES[5]);
    let result = f.upgrade(&|progress, _| {
        if progress > 0.48 && !changed.replace(true) {
            assert_eq!(fs::read(dir.join(APP)).unwrap(), b"new-QingBox.exe");
            fs::write(&late, b"my edits").unwrap();
        }
    });
    assert!(result.is_err() && changed.get());
    assert_eq!(fs::read(dir.join(APP))?, APP.as_bytes());
    assert_eq!(fs::read(&late)?, b"my edits");
    assert_eq!(f.scope.update_from()?.as_deref(), Some("1.0.1"));
    assert!(f.upgrade(&|_, _| {}).is_err());
    Ok(())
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
                &f.scope.software,
                &dir.join(APP),
                Action::Inspect,
                Feature::Menu,
            )
        };
        assert_eq!(state()?, Status::Enabled);
        explorer::apply_feature(
            &f.scope.software,
            &dir.join(APP),
            Action::Enable,
            Feature::OpenWith,
        )?;
        assert!(f.remove()?.notes.is_empty());
        assert_eq!(
            explorer::apply_feature(
                &f.scope.software,
                &dir.join(APP),
                Action::Inspect,
                Feature::OpenWith
            )?,
            Status::Disabled
        );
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
fn unavailable_install_location_uses_the_user_directory_once() -> Result<()> {
    let mut f = Fixture::new()?;
    let backup = f._tmp.path().join("Apps").join("QingBox");
    f.options.fallback = Some(backup.clone());
    let payload = payload()?;
    let mut attempts = Vec::new();
    let (dir, (hashes, summary)) = install_location(&f.options, |dir| {
        attempts.push(dir.to_owned());
        if dir == f.options.dir {
            return Err(io::Error::from_raw_os_error(5)).context("测试目录禁止写入");
        }
        place_files(dir, &payload, &digest(&payload), &|_, _| {})
    })?;
    assert_eq!(dir, backup);
    assert_eq!(attempts, [f.options.dir.clone(), backup.clone()]);
    finish_install(&f.scope, &f.options, dir, hashes, summary, &|_, _| {})?;
    assert_eq!(f.scope.installed()?.as_deref(), Some(dir));
    assert!(!f.options.dir.exists());
    uninstall(&f.scope, dir, &|_, _| {})?;
    assert!(!backup.exists());
    Ok(())
}

#[test]
fn fallback_respects_opt_out_existing_locations_and_integrity_failures() -> Result<()> {
    let mut f = Fixture::new()?;
    let mut attempts = 0;
    let denied = || io::Error::from_raw_os_error(5);
    assert!(
        install_location::<()>(&f.options, |_| {
            attempts += 1;
            Err(denied().into())
        })
        .is_err()
    );
    assert_eq!(attempts, 1);
    let other = f._tmp.path().join("Programs").join("QingBox");
    f.options.fallback = Some(other.clone());
    let bytes = payload()?;
    assert!(install(&f.scope, &f.options, &bytes, "bad", &|_, _| {}).is_err());
    assert!(!other.exists());
    fs::create_dir(&other)?;
    fs::write(other.join(APP), b"original")?;
    let result = install_location(&f.options, |dir| {
        if dir == f.options.dir {
            return Err(denied().into());
        }
        place_files(dir, &bytes, &digest(&bytes), &|_, _| {})
    });
    assert!(result.is_err());
    assert_eq!(fs::read(other.join(APP))?, b"original");
    assert!(f.scope.installed()?.is_none());
    Ok(())
}

#[test]
fn locked_child_blocks_the_old_rename_but_not_the_install() -> Result<()> {
    use std::cell::{Cell, RefCell};
    let f = Fixture::new()?;
    let dir = &f.options.dir;
    // With QINGBOX_PAYLOAD this also exercises the exact files embedded in Setup.
    let embedded = include_bytes!(concat!(env!("OUT_DIR"), "/payload.zip")).as_slice();
    let payload = if embedded.is_empty() {
        payload()?
    } else {
        assert_eq!(digest(embedded), env!("QINGBOX_PAYLOAD_SHA256"));
        embedded.to_vec()
    };
    let lock = RefCell::new(None);
    let fallback = Cell::new(false);
    let result = install(
        &f.scope,
        &f.options,
        &payload,
        &digest(&payload),
        &|amount, _| {
            if amount == 0.45 {
                let stage = fs::read_dir(dir.parent().unwrap())
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| {
                        p.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".QingBox-")
                    })
                    .unwrap();
                let handle = File::options()
                    .read(true)
                    .share_mode(0)
                    .open(stage.join(APP))
                    .unwrap();
                let blocked = fs::rename(&stage, dir).unwrap_err();
                eprintln!(
                    "Old directory rename failed: {blocked}. Payload: {} bytes.",
                    payload.len()
                );
                assert!(
                    matches!(blocked.raw_os_error(), Some(5 | 32 | 33)),
                    "{blocked:?}"
                );
                lock.replace(Some(handle));
            } else if amount == 0.52 {
                fallback.set(true);
            } else if amount == 0.60 {
                assert!(dir.join(APP).is_file());
                lock.take();
            }
        },
    )?;
    assert!(fallback.get() && result.notes.is_empty());
    let key = f.scope.owned()?.unwrap();
    let mut original = zip::ZipArchive::new(Cursor::new(&payload))?;
    for file in FILES {
        let hash = key.get_value::<String, _>(format!("Hash.{file}"))?;
        let mut contents = Vec::new();
        original.by_name(file)?.read_to_end(&mut contents)?;
        assert_eq!(hash, digest(&contents));
        assert!(matches_hash(&dir.join(file), &hash));
    }
    drop(key);
    f.remove()?;
    assert!(!dir.exists());
    Ok(())
}

#[test]
fn target_created_mid_install_stays_untouched() -> Result<()> {
    let f = Fixture::new()?;
    let dir = &f.options.dir;
    let bytes = payload()?;
    let err = install(
        &f.scope,
        &f.options,
        &bytes,
        &digest(&bytes),
        &|amount, _| {
            if amount == 0.45 {
                fs::create_dir(dir).unwrap();
                fs::write(dir.join(APP), b"foreign").unwrap();
            }
        },
    )
    .err()
    .unwrap();
    assert!(err.to_string().contains("保留原有文件"));
    assert_eq!(fs::read(dir.join(APP))?, b"foreign");
    assert_eq!(fs::read_dir(dir)?.count(), 1);
    assert!(f.scope.installed()?.is_none());
    Ok(())
}

#[test]
fn failed_file_install_removes_only_its_own_writes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path();
    let data = payload()?;
    let foreign = path.join(UNINSTALL);
    // Identical bytes do not confer ownership of a file that was already present.
    fs::write(&foreign, UNINSTALL.as_bytes())?;
    assert!(unpack(&data, &digest(&data), path).is_err());
    assert_eq!(fs::read(&foreign)?, UNINSTALL.as_bytes());
    assert_eq!(fs::read_dir(path)?.count(), 1);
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
    explorer::apply_feature(&f.scope.software, other, Action::Enable, Feature::Menu)?;
    f.remove()?;
    assert_eq!(
        explorer::apply_feature(&f.scope.software, other, Action::Inspect, Feature::Menu)?,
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
