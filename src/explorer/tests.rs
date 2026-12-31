use super::*;
use std::path::PathBuf;

fn apply(root: &RegKey, exe: &Path, op: Action) -> Result<Status> {
    apply_feature(root, exe, op, Feature::Menu)
}

struct Branch(String);

#[test]
fn default_guide_reuses_installed_copy_and_repairs_a_missing_one() -> Result<()> {
    let (_guard, software, classes) = isolated();
    let dir = tempfile::tempdir()?;
    let installed = dir.path().join("轻 匣.exe");
    std::fs::write(&installed, [])?;
    let portable = dir.path().join("portable.exe");
    let original = classes.create_subkey(".zip")?.0;
    original.set_value("", &"Previous.Application")?;
    assert!(ensure_candidate(&software, &installed)?);
    assert!(!ensure_candidate(&software, &installed)?);
    assert!(!ensure_candidate(&software, &portable)?);
    let command = classes.open_subkey(r"QingBox.Archive\shell\open\command")?;
    assert!(matches_value(
        &command,
        "",
        &quoted(&installed, r#" --open "%1""#)
    )?);
    std::fs::remove_file(&installed)?;
    assert!(ensure_candidate(&software, &portable)?);
    assert!(matches_value(
        &command,
        "",
        &quoted(&portable, r#" --open "%1""#)
    )?);
    assert!(matches_value(&original, "", &"Previous.Application")?);
    Ok(())
}

#[test]
fn open_with_is_independent_and_preserves_foreign_values() -> Result<()> {
    let (_guard, software, root) = isolated();
    let exe = Path::new(r"C:\Tools\QingBox.exe");
    let key = root.create_subkey(r".zip\OpenWithProgids")?.0;
    key.set_value("Other", &"old")?;
    let set = |op| apply_feature(&software, exe, op, Feature::OpenWith);
    assert_eq!(set(Action::Inspect)?, Status::Disabled);
    set(Action::Enable)?;
    assert_eq!(set(Action::Inspect)?, Status::Enabled);
    assert_eq!(apply(&software, exe, Action::Inspect)?, Status::Disabled);
    assert_eq!(key.get_raw_value(PROGID)?.vtype, winreg::enums::REG_NONE);
    let apps = software.open_subkey("RegisteredApplications")?;
    assert!(matches_value(&apps, APP, &CAPABILITIES)?);
    let types = root.open_subkey(r"QingBox.Archive\Capabilities\FileAssociations")?;
    for ext in ARCHIVE_EXTENSIONS {
        assert!(matches_value(&types, &format!(".{ext}"), &PROGID)?);
    }
    drop(types);
    let cmd = root.open_subkey(r"QingBox.Archive\shell\open\command")?;
    assert!(matches_value(&cmd, "", &quoted(exe, r#" --open "%1""#))?);
    drop(cmd);
    set(Action::Remove)?;
    assert!(apps.get_raw_value(APP).is_err());
    assert_eq!(set(Action::Inspect)?, Status::Disabled);
    assert!(matches_value(&key, "Other", &"old")?);
    assert!(key.get_raw_value(PROGID).is_err());
    Ok(())
}

#[test]
fn default_app_conflicts_roll_back_without_touching_other_handlers() -> Result<()> {
    let (_guard, software, classes) = isolated();
    let apps = software.create_subkey("RegisteredApplications")?.0;
    apps.set_value(APP, &"Foreign")?;
    let exe = Path::new(r"C:\QingBox.exe");
    let set = |op| apply_feature(&software, exe, op, Feature::OpenWith);
    assert!(set(Action::Enable).is_err());
    assert!(classes.open_subkey(PROGID).is_err());
    assert!(matches_value(&apps, APP, &"Foreign")?);
    apps.delete_value(APP)?;
    set(Action::Enable)?;
    apps.delete_value(APP)?;
    assert_eq!(set(Action::Inspect)?, Status::Outdated);
    set(Action::Enable)?;
    assert_eq!(set(Action::Inspect)?, Status::Enabled);
    Ok(())
}

#[test]
fn update_legacy_static_menu_in_place() -> Result<()> {
    let (_guard, software, root) = isolated();
    let exe = Path::new(r"D:\工具\QingBox.exe");
    let key = root.create_subkey(r"*\shell\QingBox.Compress")?.0;
    key.set_value(OWNER, &SIGNATURE)?;
    key.set_value("MultiSelectModel", &"Single")?;
    key.create_subkey("command")?.0.set_value("", &"old")?;
    assert_eq!(apply(&software, exe, Action::Inspect)?, Status::Outdated);
    apply(&software, exe, Action::Enable)?;
    assert_eq!(apply(&software, exe, Action::Inspect)?, Status::Enabled);
    assert!(key.open_subkey("DropTarget").is_ok());
    Ok(())
}

impl Drop for Branch {
    fn drop(&mut self) {
        HKCU.delete_subkey_all(&self.0).unwrap();
    }
}

// Mirror the permissions used in production. No test routes through Software\Classes.
fn isolated() -> (Branch, RegKey, RegKey) {
    let tmp = tempfile::tempdir().unwrap();
    let path = format!(
        r"Software\QingBoxTest-{}-{}",
        std::process::id(),
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let (_, created) = HKCU.create_subkey(&path).unwrap();
    assert_eq!(created, REG_CREATED_NEW_KEY);
    let root = HKCU.open_subkey(&path).unwrap();
    let classes = root.create_subkey("Classes").unwrap().0;
    (Branch(path), root, classes)
}

#[test]
fn enable_repair_relocate_and_remove_preserve_defaults() -> Result<()> {
    use Action::*;
    let (_guard, software, root) = isolated();
    let exe = Path::new(r"C:\应用 & 备份\轻 匣.exe");
    let moved = Path::new(r"D:\新位置\QingBox.exe");
    root.create_subkey(".zip")?
        .0
        .set_value("", &"Existing.Application")?;
    let other = r"SystemFileAssociations\.zip\shell\Other";
    root.create_subkey(other)?.0.set_value("", &"retain")?;
    assert_eq!(apply(&software, exe, Inspect)?, Status::Disabled);
    assert!(root.open_subkey("*").is_err());
    for _ in 0..2 {
        apply(&software, exe, Enable)?;
        assert_eq!(apply(&software, exe, Inspect)?, Status::Enabled);
    }
    for class in ["*", "Directory"] {
        let key = root.open_subkey(format!(r"{class}\shell\QingBox.Seven"))?;
        assert!(matches_value(&key, "MUIVerb", &"轻匣 · 压缩为同名 7Z")?);
        assert!(matches_value(&key, "MultiSelectModel", &"Single")?);
    }
    for verb in menu(exe) {
        if verb.path.starts_with("CLSID") {
            continue;
        }
        let key = root.open_subkey(&verb.path)?;
        assert!(matches_value(&key, "NeverDefault", &"")?);
        let id: String = key.open_subkey("DropTarget")?.get_value("CLSID")?;
        let intent = Intent::ALL.into_iter().find(|i| i.guid() == id).unwrap();
        let model = if intent.single_item() {
            "Single"
        } else {
            "Player"
        };
        assert!(matches_value(&key, "MultiSelectModel", &model)?);
        let server = root.open_subkey(format!(r"CLSID\{id}\LocalServer32"))?;
        assert!(matches_value(
            &server,
            "",
            &quoted(exe, &format!(" --shell {}", intent.option()))
        )?);
        let cmd = key.open_subkey("command")?;
        assert!(matches_value(
            &cmd,
            "",
            &quoted(exe, &format!(r#" {} "%1""#, intent.option()))
        )?);
    }
    assert_eq!(apply(&software, moved, Inspect)?, Status::Outdated);
    apply(&software, moved, Enable)?;
    assert_eq!(apply(&software, moved, Inspect)?, Status::Enabled);
    root.delete_subkey(r"Directory\shell\QingBox.Compress\command")?;
    root.delete_subkey_all(r"SystemFileAssociations\.zip\shell\QingBox.Extract")?;
    assert_eq!(apply(&software, moved, Inspect)?, Status::Outdated);
    apply(&software, moved, Enable)?;
    assert_eq!(apply(&software, moved, Inspect)?, Status::Enabled);
    for _ in 0..2 {
        apply(&software, exe, Remove)?;
        assert_eq!(apply(&software, moved, Inspect)?, Status::Disabled);
    }
    assert!(matches_value(
        &root.open_subkey(".zip")?,
        "",
        &"Existing.Application"
    )?);
    assert!(matches_value(&root.open_subkey(other)?, "", &"retain")?);
    Ok(())
}

#[test]
fn foreign_verb_or_unknown_content_rolls_back_all_changes() -> Result<()> {
    use Action::*;
    let (_guard, software, root) = isolated();
    let exe = Path::new(r"C:\Tools\QingBox.exe");
    let path = r"SystemFileAssociations\.cab\shell\QingBox.Extract";
    root.create_subkey(path)?.0.set_value("", &"someone else")?;
    assert!(apply(&software, exe, Enable).is_err());
    assert!(root.open_subkey(r"*\shell\QingBox.Compress").is_err());
    assert!(root.open_subkey(r"*\shell\QingBox.Seven").is_err());
    assert!(root.open_subkey(r"Directory\shell\QingBox.Seven").is_err());
    assert!(matches_value(
        &root.open_subkey(path)?,
        "",
        &"someone else"
    )?);
    root.delete_subkey(path)?;
    apply(&software, exe, Enable)?;
    let extra = format!(r"{path}\command\other");
    root.create_subkey(&extra)?;
    assert!(apply(&software, exe, Remove).is_err());
    assert!(root.open_subkey(&extra).is_ok());
    assert!(
        root.open_subkey(r"*\shell\QingBox.Compress\command")
            .is_ok()
    );
    root.delete_subkey(&extra)?;
    root.create_subkey(path)?.0.set_value("foreign", &123u32)?;
    assert!(apply(&software, exe, Remove).is_err());
    root.create_subkey(path)?.0.delete_value("foreign")?;
    assert_eq!(apply(&software, exe, Inspect)?, Status::Enabled);
    Ok(())
}

#[test]
fn ambiguous_executable_paths_do_not_install_verbs() -> Result<()> {
    let (_guard, software, root) = isolated();
    for exe in [
        PathBuf::from("relative.exe"),
        PathBuf::from(r"C:\%1\app.exe"),
    ] {
        assert!(apply(&software, &exe, Action::Enable).is_err());
        assert_eq!(apply(&software, &exe, Action::Inspect)?, Status::Disabled);
    }
    assert!(root.enum_keys().next().is_none());
    Ok(())
}
