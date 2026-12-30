use super::*;

fn version(text: &str) -> Result<[u32; 3]> {
    text.split('.')
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("无法识别已安装的版本号。"))
}

// The first two builds stayed local. The third was briefly published as 1.1.2.
// Match their original installer records, so a later 1.1.x build with the same
// display version cannot be replaced. update() also hashes every file on disk.
pub(super) const LEGACY_BUILDS: [(&str, &str); 3] = [
    (
        "1.1.0",
        "738b524c98bab7daaff0ce4af3de234d47889e06390ce866b747b662b69271f1",
    ),
    (
        "1.1.1",
        "2304f45601b56cb23705d80b3bb78f729c20baab11101fb89bfaad9025d5bb2b",
    ),
    (
        "1.1.2",
        "7fcca90d1f03ff24d61ed19a18eb88951d3edef53d6cf99b3c40947e6e4d3060",
    ),
];

fn can_update(key: &RegKey, previous: &str) -> Result<bool> {
    let target = version(VERSION)?;
    if version(previous)? < target {
        return Ok(true);
    }
    if ([1, 0, 2]..[1, 1, 0]).contains(&target)
        && let Some((_, expected)) = LEGACY_BUILDS.iter().find(|(v, _)| *v == previous)
    {
        return Ok(key.get_value::<String, _>(format!("Hash.{APP}"))? == *expected);
    }
    Ok(false)
}

impl Scope {
    pub fn update_from(&self) -> Result<Option<String>> {
        let Some(key) = self.owned()? else {
            return Ok(None);
        };
        let previous: String = key.get_value("DisplayVersion")?;
        Ok(can_update(&key, &previous)?.then_some(previous))
    }
}

/// Only swap verified, installer-owned files. Shortcuts, preferences, and any
/// additional files in the installation directory are left where they are.
pub fn update(
    scope: &Scope,
    dir: &Path,
    previous: &str,
    payload: &[u8],
    sha: &str,
    progress: Progress<'_>,
) -> Result<Summary> {
    verify_path(dir)?;
    ensure!(
        scope.installed()?.as_deref() == Some(dir)
            && scope.update_from()?.as_deref() == Some(previous),
        "安装记录已更改或版本无需更新，请重新打开安装器。"
    );
    for sub in SUBDIRS.iter().rev() {
        ensure!(ordinary(&dir.join(sub), true)?, "安装目录不完整。");
    }
    progress(0.10, "正在校验新版安装包");
    let parent = dir.parent().context("无效安装目录")?;
    let stage = tempfile::Builder::new()
        .prefix(".QingBox-new-")
        .tempdir_in(parent)?;
    let hashes = unpack(payload, sha, stage.path())?;
    let backup = tempfile::Builder::new()
        .prefix(".QingBox-old-")
        .tempdir_in(parent)?;
    progress(0.30, "正在核对原有文件，请关闭轻匣");
    let tx = Transaction::new()?;
    let key = scope
        .software
        .open_subkey_transacted_with_flags(REG, &tx, KEY_READ | KEY_WRITE)?;
    ensure!(
        key.get_value::<String, _>("QingBox.Owner")? == OWNER
            && key.get_value::<String, _>("DisplayVersion")? == previous
            && can_update(&key, previous)?
            && Path::new(&key.get_value::<OsString, _>("InstallLocation")?) == dir,
        "安装记录发生变化，已停止更新。"
    );
    let mut old = Vec::new();
    for file in FILES {
        let hash: String = key
            .get_value(format!("Hash.{file}"))
            .context("原安装清单不完整")?;
        let path = dir.join(file);
        ensure!(
            matches_hash(&path, &hash),
            "原文件缺失、变动或被占用，已停止更新。{file}"
        );
        if file.ends_with(".exe") {
            File::options()
                .write(true)
                .open(&path)
                .with_context(|| format!("请先退出轻匣和卸载程序，再重试更新。{file}"))?;
        }
        old.push(hash);
    }
    let mut moved = Vec::new();
    let result = (|| -> Result<()> {
        for (i, file) in FILES.iter().enumerate() {
            progress(
                0.42 + 0.30 * i as f32 / FILES.len() as f32,
                "正在替换程序文件",
            );
            let path = dir.join(file);
            let saved = backup.path().join(i.to_string());
            ensure!(
                matches_hash(&path, &old[i]),
                "原文件已变动，已停止更新。{file}"
            );
            if old[i] == hashes[i] {
                continue;
            }
            qingbox_windows::publish(&path, &saved)
                .with_context(|| format!("请关闭占用此文件的程序后重试。{file}"))?;
            moved.push((i, path.clone(), saved));
            qingbox_windows::publish(&stage.path().join(file), &path)?;
            ensure!(matches_hash(&path, &hashes[i]), "新版文件校验失败。{file}");
        }
        record_version(&key, dir, &hashes)?;
        drop(key);
        tx.commit()?;
        Ok(())
    })();
    if let Err(err) = result {
        let mut failed = false;
        for (i, path, saved) in moved.into_iter().rev() {
            if matches_hash(&path, &hashes[i]) {
                let _ = qingbox_windows::publish(&path, &stage.path().join(FILES[i]));
            }
            failed |= qingbox_windows::publish(&saved, &path).is_err();
        }
        if failed {
            bail!(
                "部分文件无法还原，原文件保留在 {}。{err:#}",
                backup.keep().display()
            );
        }
        return Err(err.context("更新未完成，已还原原有程序文件"));
    }
    let mut summary = Summary::empty();
    if backup.close().is_err() {
        summary
            .notes
            .push("部分旧文件仍在使用，稍后可清理临时目录。".into());
    }
    progress(0.78, "正在更新已有的资源管理器设置");
    let exe = dir.join(APP);
    for feature in [Feature::Menu, Feature::OpenWith] {
        match explorer::refresh_owned(&scope.software, &exe, feature) {
            Ok(active) if feature == Feature::Menu => summary.classic = active,
            Ok(_) => (),
            Err(e) => summary
                .notes
                .push(format!("未更新原有的菜单或打开方式。{e}")),
        }
    }
    if scope.system {
        progress(0.88, "正在更新一级菜单，请确认 Windows 授权");
        let status = explorer::modern::run(dir, Action::Inspect).and_then(|status| {
            if status == Status::Outdated {
                explorer::modern::run(dir, Action::Enable)
            } else {
                Ok(status)
            }
        });
        match status {
            Ok(Status::Enabled) => summary.modern = true,
            Ok(Status::Disabled) => (),
            _ => summary
                .notes
                .push("一级菜单未能更新。请在轻匣的「右键菜单」中检查并重试。".into()),
        }
        qingbox_windows::refresh_shell();
    }
    Ok(summary)
}
