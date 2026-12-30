//! The only writable roots are a dedicated QingBox folder and the current user's
//! two shortcut locations. File names are constants, never read from a manifest on disk.
use anyhow::{Context, Result, bail, ensure};
use qingbox::explorer::{self, Action, Feature, Status};
use qingbox_shell::shortcuts;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Cursor, Read},
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};
use winreg::{
    HKCU, RegKey,
    enums::{KEY_READ, KEY_WRITE, REG_CREATED_NEW_KEY},
    transaction::Transaction,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
mod update;
pub use update::update;
const REG: &str = r"Microsoft\Windows\CurrentVersion\Uninstall\QingBox";
const OWNER: &str = "QingBox.Setup.v1";
const APP: &str = "QingBox.exe";
const UNINSTALL: &str = "Uninstall.exe";
const SHORTCUT: &str = "轻匣 QingBox.lnk";
const FILES: &[&str] = &[
    APP,
    "qingbox-cli.exe",
    UNINSTALL,
    "qingbox_shell.dll",
    "QingBox.Explorer.msix",
    "使用说明.txt",
    "Notices/THIRD-PARTY-NOTICES.txt",
    "Notices/dependencies.csv",
    "Notices/sources/atlas-fat-26.2.0-b.crate",
    "Notices/sources/atlas-iso9660-26.2.0-a.crate",
];
const SUBDIRS: &[&str] = &["Notices/sources", "Notices", ""];

pub struct Scope {
    software: RegKey,
    programs: PathBuf,
    desktop: PathBuf,
    system: bool,
}
impl Scope {
    pub fn user() -> Result<Self> {
        Ok(Self {
            software: HKCU.open_subkey_with_flags("Software", KEY_READ | KEY_WRITE)?,
            programs: shortcuts::programs()?,
            desktop: shortcuts::desktop()?,
            system: true,
        })
    }
    fn links(&self) -> [(PathBuf, &'static str); 2] {
        [
            (self.programs.join(SHORTCUT), "StartLink"),
            (self.desktop.join(SHORTCUT), "DesktopLink"),
        ]
    }
    fn owned(&self) -> Result<Option<RegKey>> {
        let key = match self.software.open_subkey(REG) {
            Ok(k) => k,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            key.get_value::<String, _>("QingBox.Owner").as_deref().ok() == Some(OWNER),
            "同名应用记录不属于轻匣，已保留原设置。"
        );
        Ok(Some(key))
    }
    pub fn installed(&self) -> Result<Option<PathBuf>> {
        self.owned()?
            .map(|k| {
                let path = PathBuf::from(k.get_value::<OsString, _>("InstallLocation")?);
                verify_path(&path)?;
                Ok(path)
            })
            .transpose()
    }
}
pub fn default_dir() -> Result<PathBuf> {
    Ok(shortcuts::local_data()?.join("Programs").join("QingBox"))
}

#[derive(Clone)]
pub struct Options {
    pub dir: PathBuf,
    pub desktop: bool,
    pub classic: bool,
    pub modern: bool,
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}
fn file_hash(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    ensure!(f.metadata()?.len() <= 64 << 20, "文件已超出安装清单大小。");
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect())
}

fn verify_path(path: &Path) -> Result<()> {
    use std::path::{Component, Prefix};
    ensure!(
        path.is_absolute()
            && path.file_name().is_some_and(|n| n == "QingBox")
            && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
            && !path
                .components()
                .any(|p| matches!(p, Component::ParentDir | Component::CurDir))
            && !path.as_os_str().to_string_lossy().contains(['%', '[', ']'])
            && path.as_os_str().len() < 196,
        "请选择一个较短的本地安装路径，避开 %、[ 和 ]。"
    );
    Ok(())
}
fn ordinary(path: &Path, folder: bool) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(
                m.file_attributes() & 0x400 == 0 && if folder { m.is_dir() } else { m.is_file() },
                "发现链接或未知类型，已停止操作。请检查 {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn unpack(bytes: &[u8], sha: &str, stage: &Path) -> Result<Vec<String>> {
    ensure!(
        !bytes.is_empty() && digest(bytes) == sha,
        "安装数据校验失败，请使用完整的安装程序。"
    );
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    ensure!(archive.len() == FILES.len(), "安装文件清单不匹配。");
    let mut hashes = Vec::new();
    for name in FILES {
        let mut src = archive.by_name(name)?;
        ensure!(src.is_file() && src.size() <= 64 << 20, "无效安装文件。");
        let path = stage.join(name);
        fs::create_dir_all(path.parent().context("缺少目标目录")?)?;
        let mut out = File::create_new(&path)?;
        let len = io::copy(&mut src, &mut out)?;
        ensure!(len == src.size(), "安装文件大小有误。");
        out.sync_all()?;
        drop(out);
        hashes.push(file_hash(&path)?);
    }
    Ok(hashes)
}

fn shortcut(dir: &Path, link: &Path) -> Result<String> {
    let folder = link.parent().context("找不到快捷方式目录")?;
    let tmp = tempfile::tempdir_in(folder)?;
    let input = tmp.path().join("new.lnk");
    shortcuts::shortcut(&dir.join(APP), &input)?;
    let hash = file_hash(&input)?;
    // Create exclusively, including on filesystems without hard links.
    let mut output = File::create_new(link)?;
    if let Err(err) =
        io::copy(&mut File::open(&input)?, &mut output).and_then(|_| output.sync_all())
    {
        drop(output);
        let _ = fs::remove_file(link);
        return Err(err.into());
    }
    Ok(hash)
}
fn register(
    scope: &Scope,
    dir: &Path,
    hashes: &[String],
    links: &[(PathBuf, &str, String)],
) -> Result<()> {
    let tx = Transaction::new()?;
    let (key, created) =
        scope
            .software
            .create_subkey_transacted_with_flags(REG, &tx, KEY_READ | KEY_WRITE)?;
    ensure!(created == REG_CREATED_NEW_KEY, "已经有轻匣的安装记录。");
    key.set_value("QingBox.Owner", &OWNER)?;
    key.set_value("DisplayName", &"轻匣 QingBox")?;
    key.set_value("Publisher", &"QingBox")?;
    key.set_value("InstallLocation", &dir.as_os_str())?;
    let quote = |name: &str| {
        let mut q = OsString::from("\"");
        q.push(dir.join(name));
        q.push("\"");
        q
    };
    let mut icon = quote(APP);
    icon.push(",0");
    key.set_value("DisplayIcon", &icon)?;
    key.set_value("UninstallString", &quote(UNINSTALL))?;
    key.set_value("NoRepair", &1u32)?;
    key.set_value("NoModify", &1u32)?;
    record_version(&key, dir, hashes)?;
    for (_, name, hash) in links {
        key.set_value(name, hash)?;
    }
    drop(key);
    tx.commit()?;
    Ok(())
}

fn record_version(key: &RegKey, dir: &Path, hashes: &[String]) -> Result<()> {
    key.set_value("DisplayVersion", &VERSION)?;
    let size = FILES
        .iter()
        .try_fold(0u64, |n, f| fs::metadata(dir.join(f)).map(|m| n + m.len()))?;
    key.set_value("EstimatedSize", &(size.div_ceil(1024) as u32))?;
    for (file, hash) in FILES.iter().zip(hashes) {
        key.set_value(format!("Hash.{file}"), hash)?;
    }
    Ok(())
}

fn remove_empty(dir: &Path) {
    for name in SUBDIRS {
        let path = dir.join(name);
        if ordinary(&path, true).unwrap_or(false) {
            let _ = fs::remove_dir(path);
        }
    }
}
fn matches_hash(path: &Path, hash: &str) -> bool {
    ordinary(path, false).unwrap_or(false) && file_hash(path).is_ok_and(|h| h == hash)
}
pub struct Summary {
    pub notes: Vec<String>,
    pub modern: bool,
    pub classic: bool,
}
impl Summary {
    fn empty() -> Self {
        Self {
            notes: vec![],
            modern: false,
            classic: false,
        }
    }
}
pub type Progress<'a> = &'a dyn Fn(f32, &'static str);

pub fn install(
    scope: &Scope,
    opt: &Options,
    payload: &[u8],
    sha: &str,
    progress: Progress<'_>,
) -> Result<Summary> {
    let dir = &opt.dir;
    verify_path(dir)?;
    ensure!(
        scope.installed()?.is_none(),
        "轻匣已安装，请通过原卸载程序移除后再安装。"
    );
    ensure!(
        !dir.try_exists()?,
        "目标目录已存在。请另选父目录，保留现有文件。"
    );
    let parent = dir.parent().context("请重新选择安装位置")?;
    fs::create_dir_all(parent)?;
    progress(0.1, "正在校验安装文件");
    let stage = tempfile::Builder::new()
        .prefix(".QingBox-")
        .tempdir_in(parent)?;
    let hashes = unpack(payload, sha, stage.path())?;
    progress(0.45, "正在写入程序和使用说明");
    // Windows never replaces an existing directory with this rename.
    fs::rename(stage.path(), dir).context("无法写入此位置，请选择其他目录")?;
    let _ = stage.keep();
    let mut summary = Summary::empty();
    let mut links = Vec::new();
    for (path, name) in scope.links() {
        if name == "DesktopLink" && !opt.desktop {
            continue;
        }
        match shortcut(dir, &path) {
            Ok(h) => links.push((path, name, h)),
            Err(_) => summary.notes.push(format!(
                "未创建{}快捷方式，请检查是否已有同名文件。",
                if name == "StartLink" {
                    "开始菜单"
                } else {
                    "桌面"
                }
            )),
        }
    }
    if let Err(e) = register(scope, dir, &hashes, &links) {
        for (path, _, hash) in &links {
            if matches_hash(path, hash) {
                let _ = fs::remove_file(path);
            }
        }
        for (name, hash) in FILES.iter().zip(hashes) {
            let p = dir.join(name);
            if matches_hash(&p, &hash) {
                let _ = fs::remove_file(p);
            }
        }
        remove_empty(dir);
        return Err(e.context("Windows 应用列表注册失败，已尝试撤回安装"));
    }
    progress(0.7, "正在设置经典右键菜单");
    if opt.classic {
        match explorer::apply_feature(
            &scope.software,
            &dir.join(APP),
            Action::Enable,
            Feature::Menu,
        ) {
            Ok(Status::Enabled) => summary.classic = true,
            _ => summary
                .notes
                .push("经典菜单未启用，可在轻匣中重新检查。".to_owned()),
        }
    }
    if opt.modern && scope.system {
        progress(0.84, "正在注册一级菜单，请确认 Windows 授权");
        match explorer::modern::run(dir, Action::Enable) {
            Ok(Status::Enabled) => summary.modern = true,
            Err(e) => summary.notes.push(format!("一级菜单未启用。{e}")),
            _ => summary
                .notes
                .push("未确认一级菜单注册，请在轻匣中重新检查。".to_owned()),
        }
    }
    if scope.system {
        qingbox_windows::refresh_shell();
    }
    Ok(summary)
}

fn deferred_uninstall(path: &Path, hash: &str) -> Result<()> {
    // The loaded executable cannot be unlinked while the wizard window is open.
    // Wait for this exact process, recheck its SHA, then remove only that executable
    // and its now-empty directory. All names are literal; no recursive operation.
    let ps = qingbox_windows::windows_directory()
        .context("找不到 Windows 目录")?
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    Command::new(&ps)
        .env(
            "PSModulePath",
            ps.parent().context("无法定位系统模块")?.join("Modules"),
        )
        .current_dir(ps.parent().context("找不到 Windows 目录")?)
        .env("QINGBOX_SOURCE", path)
        .env("QINGBOX_HASH", hash)
        .env("QINGBOX_PID", std::process::id().to_string())
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("finish.ps1"),
        ])
        .creation_flags(0x0800_0000)
        .spawn()
        .context("无法安排卸载程序退出后的清理")?;
    Ok(())
}

pub fn uninstall(scope: &Scope, dir: &Path, progress: Progress<'_>) -> Result<Summary> {
    ensure!(
        scope.installed()?.as_deref() == Some(dir),
        "安装记录已更改，请重新打开卸载程序。"
    );
    let key = scope.owned()?.context("找不到安装记录")?;
    let mut summary = Summary::empty();
    progress(0.08, "正在核对安装清单");
    for folder in SUBDIRS.iter().rev() {
        ordinary(&dir.join(folder), true)?;
    }
    let exe = std::env::current_exe()?;
    let mut clean = Vec::new();
    let mut deferred = None;
    for file in FILES {
        let hash = key
            .get_value::<String, _>(format!("Hash.{file}"))
            .context("安装清单不完整，已停止卸载")?;
        let path = dir.join(file);
        if !ordinary(&path, false)? {
            continue;
        }
        if file_hash(&path)
            .with_context(|| format!("文件正被占用或无法访问，请关闭后重试。{}", path.display()))?
            != hash
        {
            summary.notes.push(format!("保留了内容有变化的 {file}"));
        } else if path.canonicalize()? == exe.canonicalize()? && *file == UNINSTALL {
            deferred = Some((path, hash));
        } else {
            if file.ends_with(".exe") {
                // Request write access without truncating. Open image sections
                // deny this, allowing a clean retry before any shell changes.
                File::options()
                    .write(true)
                    .open(&path)
                    .with_context(|| format!("请先退出轻匣，再重试卸载 {}", path.display()))?;
            }
            clean.push((path, hash));
        }
    }
    let links = scope
        .links()
        .into_iter()
        .filter_map(|(p, k)| Some((p, key.get_value::<String, _>(k).ok()?)))
        .collect::<Vec<_>>();
    let mut features = vec![];
    for feature in [Feature::Menu, Feature::OpenWith] {
        match explorer::apply_feature(&scope.software, &dir.join(APP), Action::Inspect, feature) {
            Ok(Status::Enabled) => features.push(feature),
            Ok(Status::Disabled) => {}
            _ => summary
                .notes
                .push("已保留有变动或指向其他位置的资源管理器设置。".to_owned()),
        }
    }
    progress(0.32, "正在检查资源管理器集成");
    if scope.system {
        // Remove checks the package's registered external path and CLSID itself,
        // even when a user has already deleted the on-disk MSIX or DLL.
        explorer::modern::run(dir, Action::Remove).context("无法移除一级菜单，已保留程序文件")?;
    }
    progress(0.59, "正在移除已登记的程序文件");
    let backup = tempfile::tempdir_in(dir.parent().context("无效的安装目录")?)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = vec![];
    let result = (|| -> Result<()> {
        for (path, hash) in &clean {
            ensure!(
                matches_hash(path, hash),
                "文件在卸载过程中发生变化，已停止操作。"
            );
            let to = backup.path().join(moved.len().to_string());
            fs::rename(path, &to)
                .with_context(|| format!("请退出正在运行的轻匣，再重试卸载 {}", path.display()))?;
            moved.push((path.clone(), to));
        }
        for feature in features {
            explorer::apply_feature(&scope.software, &dir.join(APP), Action::Remove, feature)?;
        }
        if let Some((path, hash)) = &deferred {
            deferred_uninstall(path, hash)?;
        }
        drop(key);
        scope.software.delete_subkey(REG)?;
        Ok(())
    })();
    if let Err(e) = result {
        let mut failed = false;
        for (old, new) in moved.into_iter().rev() {
            if old.exists() || fs::rename(new, old).is_err() {
                failed = true;
            }
        }
        if failed {
            bail!("程序文件无法全部回退，已保留在 {}", backup.keep().display());
        }
        return Err(e);
    }
    for (path, hash) in links {
        if matches_hash(&path, &hash) && fs::remove_file(&path).is_err() {
            summary.notes.push("快捷方式被占用，已保留。".to_owned());
        }
    }
    if backup.close().is_err() {
        summary
            .notes
            .push("部分程序文件仍在使用，已移至临时目录。".to_owned());
    }
    remove_empty(dir);
    if scope.system {
        qingbox_windows::refresh_shell();
    }
    Ok(summary)
}

#[cfg(test)]
mod tests;
