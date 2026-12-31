//! Explorer integration. Classic verbs and Open With use HKCU, Windows 11 uses package identity.
use anyhow::{Context, Result, ensure};
use qingbox_shell::EXTENSIONS as ARCHIVE_EXTENSIONS;
use std::{ffi::OsString, io, os::windows::ffi::OsStrExt, path::Path};
use winreg::{
    HKCU, RegKey,
    enums::{KEY_READ, KEY_WRITE, REG_CREATED_NEW_KEY},
    transaction::Transaction,
    types::ToRegValue,
};

use qingbox_shell::Intent;
pub mod default_apps;
pub mod modern;

pub fn has_menu_component(exe: &Path) -> bool {
    exe.with_file_name("QingBox.Explorer.msix").is_file()
        && exe.with_file_name("qingbox_shell.dll").is_file()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Feature {
    Modern,
    Menu,
    OpenWith,
}

const OWNER: &str = "QingBox.Owner";
const SIGNATURE: &str = "QingBox.Explorer.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Disabled,
    Enabled,
    Outdated,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Inspect,
    Enable,
    Remove,
}

struct Registration {
    path: String,
    values: Vec<(String, OsString)>,
    children: Vec<Registration>,
}
impl Registration {
    fn new(
        path: impl Into<String>,
        values: Vec<(&'static str, OsString)>,
        children: Vec<Self>,
    ) -> Self {
        Self {
            path: path.into(),
            values: values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            children,
        }
    }
    fn leaf(path: &str, name: &'static str, value: OsString) -> Self {
        Self::new(path, vec![(name, value)], vec![])
    }
}

fn menu(exe: &Path) -> Vec<Registration> {
    let mut keys = Vec::new();
    for intent in Intent::ALL {
        let id = intent.guid();
        keys.push(Registration::new(
            format!(r"CLSID\{id}"),
            vec![("", intent.title().into())],
            vec![Registration::leaf(
                "LocalServer32",
                "",
                quoted(exe, &format!(" --shell {}", intent.option())),
            )],
        ));
        let verb = match intent {
            Intent::Open => "Extract",
            Intent::Here => "Here",
            Intent::Folder => "Folder",
            Intent::Create => "Compress",
            Intent::ZipFolder => "ZipFolder",
            Intent::Seven => "Seven",
        };
        let classes: Vec<_> = if intent == Intent::ZipFolder {
            vec![String::from("Directory")]
        } else if matches!(intent, Intent::Create | Intent::Seven) {
            vec![String::from("*"), String::from("Directory")]
        } else {
            ARCHIVE_EXTENSIONS
                .iter()
                .map(|e| format!(r"SystemFileAssociations\.{e}"))
                .collect()
        };
        for class in classes {
            keys.push(Registration::new(
                format!(r"{class}\shell\QingBox.{verb}"),
                vec![
                    ("MUIVerb", intent.title().into()),
                    ("Icon", quoted(exe, ",0")),
                    (
                        "MultiSelectModel",
                        if intent.single_item() {
                            "Single"
                        } else {
                            "Player"
                        }
                        .into(),
                    ),
                    ("NeverDefault", OsString::new()),
                ],
                vec![
                    Registration::leaf("DropTarget", "CLSID", id.clone().into()),
                    Registration::leaf(
                        "command",
                        "",
                        quoted(exe, &format!(r#" {} "%1""#, intent.option())),
                    ),
                ],
            ));
        }
    }
    keys
}

use qingbox_shell::defaults::PROGID;
const APP: &str = "QingBox";
const CAPABILITIES: &str = r"Software\Classes\QingBox.Archive\Capabilities";
fn open_with(exe: &Path) -> Vec<Registration> {
    let mut types = Registration::new("FileAssociations", vec![], vec![]);
    types.values = ARCHIVE_EXTENSIONS
        .iter()
        .map(|ext| (format!(".{ext}"), PROGID.into()))
        .collect();
    vec![Registration::new(
        PROGID,
        vec![("", "轻匣压缩包".into())],
        vec![
            Registration::leaf("DefaultIcon", "", quoted(exe, ",0")),
            Registration::new(
                "Capabilities",
                vec![
                    ("ApplicationName", APP.into()),
                    (
                        "ApplicationDescription",
                        "轻匣 · 在本机浏览和解压压缩包".into(),
                    ),
                    ("ApplicationIcon", quoted(exe, ",0")),
                ],
                vec![types],
            ),
            Registration::new(
                "shell",
                vec![],
                vec![Registration::new(
                    "open",
                    vec![],
                    vec![Registration::leaf(
                        "command",
                        "",
                        quoted(exe, r#" --open "%1""#),
                    )],
                )],
            ),
            Registration::new(
                "Application",
                vec![
                    ("ApplicationName", qingbox_shell::defaults::APP_NAME.into()),
                    ("ApplicationIcon", quoted(exe, ",0")),
                ],
                vec![],
            ),
        ],
    )]
}

fn quoted(exe: &Path, suffix: &str) -> OsString {
    let mut value = OsString::from("\"");
    value.push(exe);
    value.push("\"");
    value.push(suffix);
    value
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn matches_value(key: &RegKey, name: &str, expected: &impl ToRegValue) -> io::Result<bool> {
    Ok(optional(key.get_raw_value(name))?.is_some_and(|raw| raw == expected.to_reg_value()))
}

// Refuse to adopt a foreign verb, or to remove unrelated values even under an owned key.
fn check_contents(key: &RegKey, allowed: &[&str], children: &[&str]) -> Result<()> {
    for name in key.enum_keys() {
        let name = name?;
        ensure!(
            children.iter().any(|v| name.eq_ignore_ascii_case(v)),
            "菜单包含未知子项，已停止更改。"
        );
    }
    for entry in key.enum_values() {
        let (name, _) = entry?;
        ensure!(
            allowed.iter().any(|v| name.eq_ignore_ascii_case(v)),
            "菜单包含未知设置，已停止更改。"
        );
    }
    Ok(())
}

struct Change<'a> {
    tx: &'a Transaction,
    root: &'a RegKey,
    operation: Action,
    present: bool,
    current: bool,
}

impl Change<'_> {
    fn tree(&mut self, key: &Registration, parent: Option<&str>) -> Result<()> {
        let path = parent.map_or_else(|| key.path.clone(), |p| format!(r"{p}\{}", key.path));
        let (k, new) = if self.operation == Action::Enable {
            let (k, disposition) = self.root.create_subkey_transacted_with_flags(
                &path,
                self.tx,
                KEY_READ | KEY_WRITE,
            )?;
            (k, disposition == REG_CREATED_NEW_KEY)
        } else {
            let Some(k) = optional(self.root.open_subkey_transacted(&path, self.tx))? else {
                self.current = false;
                return Ok(());
            };
            (k, false)
        };
        self.present = true;
        let mut names: Vec<_> = key.values.iter().map(|(name, _)| name.as_str()).collect();
        if parent.is_none() {
            names.push(OWNER);
            if new {
                k.set_value(OWNER, &SIGNATURE)?;
            } else {
                ensure!(
                    matches_value(&k, OWNER, &SIGNATURE)?,
                    "发现同名的其他注册项，保留原设置。"
                );
            }
        }
        if !new {
            let children: Vec<_> = key.children.iter().map(|c| c.path.as_str()).collect();
            check_contents(&k, &names, &children)?;
        }
        for (name, value) in &key.values {
            match self.operation {
                Action::Inspect => self.current &= matches_value(&k, name, value)?,
                Action::Enable => k.set_value(name, value)?,
                Action::Remove => (),
            }
        }
        drop(k);
        for child in &key.children {
            self.tree(child, Some(&path))?;
        }
        if self.operation == Action::Remove {
            self.root.delete_subkey_transacted(&path, self.tx)?;
        }
        Ok(())
    }

    // Only manage our own value in shared extension keys. Leave UserChoice alone.
    fn registration(&mut self, software: &RegKey) -> Result<()> {
        let path = "RegisteredApplications";
        let key = match self.operation {
            Action::Enable => {
                software
                    .create_subkey_transacted_with_flags(path, self.tx, KEY_READ | KEY_WRITE)?
                    .0
            }
            op => {
                let access = if op == Action::Remove {
                    KEY_READ | KEY_WRITE
                } else {
                    KEY_READ
                };
                let Some(key) =
                    optional(software.open_subkey_transacted_with_flags(path, self.tx, access))?
                else {
                    self.current = false;
                    return Ok(());
                };
                key
            }
        };
        if let Some(value) = optional(key.get_raw_value(APP))? {
            ensure!(
                value == CAPABILITIES.to_reg_value(),
                "系统中已有其他 QingBox 注册，已保留原设置。"
            );
            self.present = true;
            if self.operation == Action::Remove {
                key.delete_value(APP)?;
            }
        } else if self.operation == Action::Enable {
            key.set_value(APP, &CAPABILITIES)?;
        } else {
            self.current = false;
        }
        Ok(())
    }

    fn associations(&mut self) -> Result<()> {
        use winreg::{RegValue, enums::REG_NONE};
        let empty = RegValue {
            vtype: REG_NONE,
            bytes: std::borrow::Cow::Borrowed(&[]),
        };
        for ext in ARCHIVE_EXTENSIONS {
            let path = format!(r".{ext}\OpenWithProgids");
            let key = if self.operation == Action::Enable {
                self.root
                    .create_subkey_transacted_with_flags(&path, self.tx, KEY_READ | KEY_WRITE)?
                    .0
            } else {
                let access = if self.operation == Action::Inspect {
                    KEY_READ
                } else {
                    KEY_READ | KEY_WRITE
                };
                let Some(key) = optional(
                    self.root
                        .open_subkey_transacted_with_flags(&path, self.tx, access),
                )?
                else {
                    self.current = false;
                    continue;
                };
                key
            };
            if let Some(raw) = optional(key.get_raw_value(PROGID))? {
                ensure!(raw == empty, "发现冲突的打开方式，已保留原设置。");
                self.present = true;
                if self.operation == Action::Remove {
                    key.delete_value(PROGID)?;
                }
            } else if self.operation == Action::Enable {
                key.set_raw_value(PROGID, &empty)?;
            } else {
                self.current = false;
            }
        }
        Ok(())
    }
}

pub fn apply_feature(
    software: &RegKey,
    exe: &Path,
    operation: Action,
    feature: Feature,
) -> Result<Status> {
    if feature == Feature::Modern {
        return modern::run(exe.parent().context("未找到菜单安装位置")?, operation);
    }
    if operation == Action::Enable {
        ensure!(
            exe.is_absolute()
                && !exe
                    .as_os_str()
                    .encode_wide()
                    .any(|ch| ch == u16::from(b'%')),
            "请将轻匣移至路径中不含 % 的本地文件夹，再启用。"
        );
    }
    let classes = software
        .open_subkey("Classes")
        .context("无法访问当前用户的文件类型设置")?;
    let tx = Transaction::new().context("无法启动注册表事务")?;
    let mut change = Change {
        root: &classes,
        tx: &tx,
        operation,
        present: false,
        current: true,
    };
    let keys = match feature {
        Feature::Modern => anyhow::bail!("一级菜单由 Windows 应用包管理"),
        Feature::Menu => menu(exe),
        Feature::OpenWith => open_with(exe),
    };
    for key in &keys {
        change.tree(key, None)?;
    }
    if feature == Feature::OpenWith {
        change.associations()?;
        change.registration(software)?;
    }
    if operation == Action::Inspect {
        return Ok(if !change.present {
            Status::Disabled
        } else if change.current {
            Status::Enabled
        } else {
            Status::Outdated
        });
    }
    tx.commit().context("无法保存资源管理器更改")?;
    Ok(if operation == Action::Enable {
        Status::Enabled
    } else {
        Status::Disabled
    })
}

/// An installer update may migrate legacy registrations, but must leave disabled
/// features and handlers that point at a separate portable copy alone.
pub fn refresh_owned(software: &RegKey, exe: &Path, feature: Feature) -> Result<bool> {
    let (anchor, suffix) = match feature {
        Feature::Menu => (
            r"Classes\Directory\shell\QingBox.Compress",
            r#" --create "%1""#,
        ),
        Feature::OpenWith => (r"Classes\QingBox.Archive", r#" --open "%1""#),
        Feature::Modern => anyhow::bail!("一级菜单由 Windows 管理"),
    };
    match apply_feature(software, exe, Action::Inspect, feature)? {
        Status::Enabled => return Ok(true),
        Status::Disabled => return Ok(false),
        Status::Outdated => (),
    }
    let key = software.open_subkey(anchor)?;
    let command = key.open_subkey(if feature == Feature::Menu {
        "command"
    } else {
        r"shell\open\command"
    })?;
    if !matches_value(&key, OWNER, &SIGNATURE)?
        || !matches_value(&command, "", &quoted(exe, suffix))?
    {
        return Ok(false);
    }
    apply_feature(software, exe, Action::Enable, feature)?;
    Ok(true)
}

pub fn run(action: Action, feature: Feature) -> Result<Status> {
    let exe = std::env::current_exe().context("无法确定轻匣的位置")?;
    let software = HKCU
        .open_subkey("Software")
        .context("无法访问当前用户的设置")?;
    let status = apply_feature(&software, &exe, action, feature)?;
    if action != Action::Inspect {
        qingbox_windows::refresh_shell();
    }
    Ok(status)
}

/// A portable copy must not redirect working associations away from the installed app.
fn ensure_candidate(software: &RegKey, exe: &Path) -> Result<bool> {
    match apply_feature(software, exe, Action::Inspect, Feature::OpenWith)? {
        Status::Enabled => return Ok(false),
        Status::Disabled => (),
        Status::Outdated => {
            if let Some(key) =
                optional(software.open_subkey(r"Classes\QingBox.Archive\shell\open\command"))?
                && let Some(command) = optional(key.get_value::<String, _>(""))?
                && let Some(other) = command
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix(r#"" --open "%1""#))
                    .map(Path::new)
                && other.is_absolute()
                && other.is_file()
                && apply_feature(software, other, Action::Inspect, Feature::OpenWith)?
                    == Status::Enabled
            {
                return Ok(false);
            }
        }
    }
    apply_feature(software, exe, Action::Enable, Feature::OpenWith)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
