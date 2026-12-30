//! The lease holds only a random directory name and a physical file identity.
//! A name prefix alone never grants permission to clean up a directory.
use crate::Progress;
use anyhow::{Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const PREFIX: &str = ".qingbox-";
const RANDOM: usize = 20;

#[cfg(windows)]
use qingbox_windows::directory_id;
#[cfg(unix)]
fn directory_id(path: &Path) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!("{}-{}", meta.dev(), meta.ino()))
}

fn leases() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("QingBox/tasks"))
}

struct Lease {
    path: PathBuf,
    file: Option<File>,
}

impl Lease {
    fn register(path: &Path, root: &Path) -> io::Result<Self> {
        let id = directory_id(path)?;
        fs::create_dir_all(root)?;
        let lock = root.join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        let mut file = File::create_new(&lock)?;
        file.try_lock().map_err(io::Error::from)?;
        write!(file, "QingBox/1 {id}")?;
        file.flush()?;
        Ok(Self {
            path: lock,
            file: Some(file),
        })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.file.take();
        let _ = fs::remove_file(&self.path);
    }
}

pub struct Stage {
    // Fields drop in order. Keep the lease while the directory is being cleaned.
    dir: TempDir,
    _lease: Option<Lease>,
}
impl Stage {
    pub fn new(parent: &Path) -> io::Result<Self> {
        Self::at(parent, leases().as_deref())
    }
    fn at(parent: &Path, registry: Option<&Path>) -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(RANDOM)
            .tempdir_in(parent)?;
        // A read-only profile must not block normal portable operation.
        let lease = registry.and_then(|root| Lease::register(dir.path(), root).ok());
        Ok(Self { dir, _lease: lease })
    }
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

struct Candidate {
    path: PathBuf,
    lock: PathBuf,
    id: String,
}

impl Candidate {
    fn claim(&self) -> Option<File> {
        if directory_id(&self.path).ok()? != self.id {
            return None;
        }
        let meta = fs::symlink_metadata(&self.lock).ok()?;
        if !meta.is_file() || meta.len() > 128 {
            return None;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.lock)
            .ok()?;
        file.try_lock().ok()?;
        let mut value = String::new();
        (&file).take(129).read_to_string(&mut value).ok()?;
        (value == format!("QingBox/1 {}", self.id)).then_some(file)
    }
}

/// A manual, non-recursive scan. Deletion is a separate action and rechecks each identity.
#[derive(Default)]
pub struct Interrupted {
    items: Vec<Candidate>,
}
impl Interrupted {
    pub fn scan(parent: &Path, progress: &Progress) -> Result<Self> {
        let Some(root) = leases() else {
            return Ok(Self::default());
        };
        Self::scan_at(parent, &root, progress)
    }
    fn scan_at(parent: &Path, root: &Path, progress: &Progress) -> Result<Self> {
        let mut items = Vec::new();
        for entry in fs::read_dir(parent)? {
            progress.check()?;
            let entry = entry?;
            let name = entry.file_name();
            let Some(suffix) = name.to_str().and_then(|n| n.strip_prefix(PREFIX)) else {
                continue;
            };
            if suffix.len() != RANDOM || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
                continue;
            }
            let path = entry.path();
            let Ok(id) = directory_id(&path) else {
                continue;
            };
            let item = Candidate {
                path,
                id,
                lock: root.join(name),
            };
            if item.claim().is_some() {
                items.push(item);
            }
        }
        Ok(Self { items })
    }
    pub fn count(&self) -> usize {
        self.items.len()
    }
    pub fn discard(self, progress: &Progress) -> Result<usize> {
        let mut completed = 0;
        for item in self.items {
            progress.check()?;
            let Some(lock) = item.claim() else { continue };
            let parent = item.path.parent().context("缺少父目录")?;
            let container = tempfile::Builder::new()
                .prefix(".qingbox-clean-")
                .tempdir_in(parent)?;
            let claimed = container.path().join("claimed");
            crate::archive::publish::move_new(&item.path, &claimed)?;
            if directory_id(&claimed).ok().as_ref() != Some(&item.id) {
                // Never let the temporary directory destructor delete a substituted object.
                let _ = container.keep();
                let _ = crate::archive::publish::move_new(&claimed, &item.path);
                anyhow::bail!("暂存目录已变化，已停止清理");
            }
            let holder = container.keep();
            if let Err(err) = fs::remove_dir_all(&claimed) {
                let _ = crate::archive::publish::move_new(&claimed, &item.path);
                let _ = fs::remove_dir(&holder);
                return Err(err).context("无法清理暂存目录");
            }
            fs::remove_dir(holder)?;
            drop(lock);
            fs::remove_file(item.lock)?;
            completed += 1;
        }

        Ok(completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_never_touches_live_untracked_or_substituted_directories() {
        let work = tempfile::tempdir().unwrap();
        let p = work.path();
        let leases = p.join("locks");
        let progress = Progress::default();
        let scan = || Interrupted::scan_at(p, &leases, &progress).unwrap();
        let mut stale = Stage::at(p, Some(&leases)).unwrap();
        let active = Stage::at(p, Some(&leases)).unwrap();
        fs::create_dir(p.join(".qingbox-01234567890123456789")).unwrap();
        assert_eq!(scan().count(), 0);
        // Simulate process termination: file locks close, the lease and files remain.
        let mut lease = stale._lease.take().unwrap();
        lease.file.take();
        std::mem::forget(lease);
        let old = stale.dir.keep();
        let plan = scan();
        assert_eq!(plan.count(), 1);
        fs::rename(&old, p.join("quarantined")).unwrap();
        fs::create_dir(&old).unwrap();
        fs::write(old.join("mine"), "keep").unwrap();
        assert_eq!(plan.discard(&progress).unwrap(), 0);
        assert!(old.join("mine").is_file());
        fs::rename(&old, p.join("keep")).unwrap();
        fs::rename(p.join("quarantined"), &old).unwrap();
        assert_eq!(scan().discard(&progress).unwrap(), 1);
        assert!(!old.exists() && active.path().is_dir() && p.join("keep/mine").is_file());
    }
}
