use super::*;
use std::path::PathBuf;

fn apply(root: &RegKey, exe: &Path, op: Action) -> Result<Status> {
    apply_feature(root, exe, op, Feature::Menu)
}

struct Branch(String);

#[test]
fn open_with_is_independent_and_preserves_foreign_values() -> Result<()> {
    let (_guard, root) = isolated();
    let exe = Path::new(r"C:\Tools\QingBox.exe");
    let key = root.create_subkey(r".zip\OpenWithProgids")?.0;
    key.set_value("Other", &"old")?;
    let set = |op| apply_feature(&root, exe, op, Feature::OpenWith);
    assert_eq!(set(Action::Inspect)?, Status::Disabled);
    set(Action::Enable)?;
    assert_eq!(set(Action::Inspect)?, Status::Enabled);
    assert_eq!(apply(&root, exe, Action::Inspect)?, Status::Disabled);
    assert_eq!(key.get_raw_value(PROGID)?.vtype, winreg::enums::REG_NONE);
    set(Action::Remove)?;
    assert_eq!(set(Action::Inspect)?, Status::Disabled);
    assert!(matches_value(&key, "Other", &"old")?);
    assert!(key.get_raw_value(PROGID).is_err());
    Ok(())
}

#[test]
fn update_legacy_static_menu_in_place() -> Result<()> {
    let (_guard, root) = isolated();
    let exe = Path::new(r"D:\工具\QingBox.exe");
    let key = root.create_subkey(r"*\shell\QingBox.Compress")?.0;
    key.set_value(OWNER, &SIGNATURE)?;
    key.set_value("MultiSelectModel", &"Single")?;
    key.create_subkey("command")?.0.set_value("", &"old")?;
    assert_eq!(apply(&root, exe, Action::Inspect)?, Status::Outdated);
    apply(&root, exe, Action::Enable)?;
    assert_eq!(apply(&root, exe, Action::Inspect)?, Status::Enabled);
    assert!(key.open_subkey("DropTarget").is_ok());
    Ok(())
}

impl Drop for Branch {
    fn drop(&mut self) {
        HKCU.delete_subkey_all(&self.0).unwrap();
    }
}

// Mirror the permissions used in production. No test routes through Software\Classes.
fn isolated() -> (Branch, RegKey) {
    let tmp = tempfile::tempdir().unwrap();
    let path = format!(
        r"Software\QingBoxTest-{}-{}",
        std::process::id(),
        tmp.path().file_name().unwrap().to_string_lossy()
    );
    let (_, created) = HKCU.create_subkey(&path).unwrap();
    assert_eq!(created, REG_CREATED_NEW_KEY);
    let root = HKCU.open_subkey(&path).unwrap();
    (Branch(path), root)
}

#[test]
fn enable_repair_relocate_and_remove_preserve_defaults() -> Result<()> {
    use Action::*;
    let (_guard, root) = isolated();
    let exe = Path::new(r"C:\应用 & 备份\轻 匣.exe");
    let moved = Path::new(r"D:\新位置\QingBox.exe");
    root.create_subkey(".zip")?
        .0
        .set_value("", &"Existing.Application")?;
    let other = r"SystemFileAssociations\.zip\shell\Other";
    root.create_subkey(other)?.0.set_value("", &"retain")?;
    assert_eq!(apply(&root, exe, Inspect)?, Status::Disabled);
    assert!(root.open_subkey("*").is_err());
    for _ in 0..2 {
        apply(&root, exe, Enable)?;
        assert_eq!(apply(&root, exe, Inspect)?, Status::Enabled);
    }
    for verb in menu(exe) {
        if verb.path.starts_with("CLSID") {
            continue;
        }
        let key = root.open_subkey(&verb.path)?;
        assert!(matches_value(&key, "NeverDefault", &"")?);
        assert!(matches_value(&key, "MultiSelectModel", &"Player")?);
        let id: String = key.open_subkey("DropTarget")?.get_value("CLSID")?;
        let intent = Intent::ALL.into_iter().find(|i| i.guid() == id).unwrap();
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
    assert_eq!(apply(&root, moved, Inspect)?, Status::Outdated);
    apply(&root, moved, Enable)?;
    assert_eq!(apply(&root, moved, Inspect)?, Status::Enabled);
    root.delete_subkey(r"Directory\shell\QingBox.Compress\command")?;
    root.delete_subkey_all(r"SystemFileAssociations\.zip\shell\QingBox.Extract")?;
    assert_eq!(apply(&root, moved, Inspect)?, Status::Outdated);
    apply(&root, moved, Enable)?;
    assert_eq!(apply(&root, moved, Inspect)?, Status::Enabled);
    for _ in 0..2 {
        apply(&root, exe, Remove)?;
        assert_eq!(apply(&root, moved, Inspect)?, Status::Disabled);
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
    let (_guard, root) = isolated();
    let exe = Path::new(r"C:\Tools\QingBox.exe");
    let path = r"SystemFileAssociations\.cab\shell\QingBox.Extract";
    root.create_subkey(path)?.0.set_value("", &"someone else")?;
    assert!(apply(&root, exe, Enable).is_err());
    assert!(root.open_subkey(r"*\shell\QingBox.Compress").is_err());
    assert!(matches_value(
        &root.open_subkey(path)?,
        "",
        &"someone else"
    )?);
    root.delete_subkey(path)?;
    apply(&root, exe, Enable)?;
    let extra = format!(r"{path}\command\other");
    root.create_subkey(&extra)?;
    assert!(apply(&root, exe, Remove).is_err());
    assert!(root.open_subkey(&extra).is_ok());
    assert!(
        root.open_subkey(r"*\shell\QingBox.Compress\command")
            .is_ok()
    );
    root.delete_subkey(&extra)?;
    root.create_subkey(path)?.0.set_value("foreign", &123u32)?;
    assert!(apply(&root, exe, Remove).is_err());
    root.create_subkey(path)?.0.delete_value("foreign")?;
    assert_eq!(apply(&root, exe, Inspect)?, Status::Enabled);
    Ok(())
}

#[test]
fn ambiguous_executable_paths_do_not_install_verbs() -> Result<()> {
    let (_guard, root) = isolated();
    for exe in [
        PathBuf::from("relative.exe"),
        PathBuf::from(r"C:\%1\app.exe"),
    ] {
        assert!(apply(&root, &exe, Action::Enable).is_err());
        assert_eq!(apply(&root, &exe, Action::Inspect)?, Status::Disabled);
    }
    assert!(root.enum_keys().next().is_none());
    Ok(())
}
