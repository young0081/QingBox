use super::{base_name, suggested_folder};

#[cfg(test)]
#[test]
fn late_conflict_rolls_back_prior_moves() {
    let d = tempfile::tempdir().unwrap();
    let p = |name: &str| d.path().join(name);
    for name in ["a", "b", "busy"] {
        fs::write(p(name), name).unwrap();
    }
    assert!(commit(&[(p("a"), p("first")), (p("b"), p("busy"))]).is_err());
    assert!(!p("first").exists());
    for name in ["a", "b", "busy"] {
        assert_eq!(fs::read_to_string(p(name)).unwrap(), name);
    }
}
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

#[cfg(windows)]
pub(crate) use qingbox_windows::publish as move_new;
#[cfg(not(windows))]
pub(crate) fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    if occupied(to)? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

pub(super) fn occupied(to: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(to) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

pub(super) fn folder(stage: &Path, input: &Path, parent: &Path, strict: bool) -> Result<PathBuf> {
    let base = base_name(input)?;
    let target = if strict {
        let path = parent.join(&base);
        ensure!(!occupied(&path)?, "已存在同名文件或目录，已停止解压");
        path
    } else {
        suggested_folder(input, parent)?
    };
    let nested = stage.join(base);
    let from = if nested.is_dir() && fs::read_dir(stage)?.count() == 1 {
        nested.as_path()
    } else {
        stage
    };
    move_new(from, &target).context("无法提交解压结果，请检查目标位置")?;
    Ok(target)
}

/// Plan the entire batch first. Treat every existing directory as indivisible.
/// If a later move fails, reverse only earlier moves made by this call.
pub(crate) fn commit(moves: &[(PathBuf, PathBuf)]) -> Result<()> {
    for (i, (src, dest)) in moves.iter().enumerate() {
        if let Err(err) = move_new(src, dest) {
            let mut incomplete = false;
            for (origin, published) in moves[..i].iter().rev() {
                incomplete |= move_new(published, origin).is_err();
            }
            if incomplete {
                bail!("未能完成提交和回退，请检查目标目录中已写入的项目。{err}");
            }
            return Err(err).context("提交失败，目标可能被占用或已经存在");
        }
    }
    Ok(())
}

pub(super) fn here(
    stage: &Path,
    parent: &Path,
    strict: bool,
    progress: &crate::Progress,
) -> Result<PathBuf> {
    let mut entries = fs::read_dir(stage)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_unstable_by_key(|e| e.file_name());
    let mut reserved = HashSet::new();
    let mut moves = Vec::with_capacity(entries.len());
    for entry in entries {
        progress.check()?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("无效文件名"))?;
        let (stem, suffix) = if entry.file_type()?.is_file() {
            name.rfind('.')
                .filter(|i| *i > 0)
                .map_or((name.as_str(), ""), |i| name.split_at(i))
        } else {
            (name.as_str(), "")
        };
        let mut dest = parent.join(&name);
        for n in 1..=10_000 {
            progress.check()?;
            if !occupied(&dest)?
                && reserved.insert(
                    dest.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_uppercase(),
                )
            {
                break;
            }
            ensure!(!strict, "已存在同名项 {name}，已停止解压");
            ensure!(n < 10_000, "同名项目过多");
            dest = parent.join(format!("{stem} ({}){suffix}", n + 1));
        }
        moves.push((entry.path(), dest));
    }
    progress.check()?;
    commit(&moves)?;
    Ok(parent.to_owned())
}
