use crate::{Entry, MAX_BYTES, MAX_ENTRIES, Progress};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::atomic::Ordering::Relaxed};

fn reserved(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

/// 对所有后端采用相同的 Windows 文件名语义。
pub(crate) fn normalize(raw: &str) -> Result<String> {
    ensure!(!raw.starts_with(['/', '\\']), "不允许绝对路径");
    ensure!(raw.encode_utf16().count() <= 4096, "路径过长");
    let mut parts = Vec::new();
    for s in raw.split(['/', '\\']) {
        if s.is_empty() || s == "." {
            continue;
        }
        ensure!(
            s != ".."
                && !s.ends_with([' ', '.'])
                && !reserved(s)
                && !s
                    .chars()
                    .any(|c| c.is_control() || r#":*?"<>|"#.contains(c)),
            "不允许的文件名或路径"
        );
        ensure!(
            s.encode_utf16().count() <= 255 && parts.len() < 128,
            "名称或目录层级超限"
        );
        parts.push(s);
    }
    ensure!(!parts.is_empty(), "缺少有效文件名");
    Ok(parts.join("/"))
}

#[derive(Default)]
pub(crate) struct Catalog {
    // 保留显式目录，允许先出现子项再出现目录元数据。
    seen: BTreeMap<String, bool>,
    declared: u64,
}

impl Catalog {
    pub fn add(
        &mut self,
        raw: &str,
        directory: bool,
        size: Option<u64>,
        progress: &Progress,
    ) -> Result<Entry> {
        progress.check()?;
        ensure!(self.seen.len() < MAX_ENTRIES, "超过 10 万条目上限");
        let name = normalize(raw).with_context(|| format!("无法处理条目 {raw:?}"))?;
        let key = name.to_uppercase();
        ensure!(!self.seen.contains_key(&key), "同名条目冲突：{name}");
        for (slash, _) in key.match_indices('/') {
            ensure!(
                self.seen.get(&key[..slash]) != Some(&false),
                "文件与父目录冲突：{name}"
            );
        }
        if !directory {
            let prefix = format!("{key}/");
            ensure!(
                !self
                    .seen
                    .range(prefix.clone()..)
                    .next()
                    .is_some_and(|(n, _)| n.starts_with(&prefix)),
                "文件与目录冲突：{name}"
            );
        }
        self.declared = self
            .declared
            .checked_add(size.unwrap_or(0))
            .context("条目大小溢出")?;
        ensure!(self.declared <= MAX_BYTES, "声明的大小超过 64 GiB");
        self.seen.insert(key, directory);
        progress.0.entries.store(self.seen.len() as u64, Relaxed);
        Ok(Entry {
            name,
            directory,
            size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_windows_names_and_paths() {
        for name in [
            "..",
            "../a",
            r"a\..\b",
            "C:/temp",
            r"\\server\file",
            "/ab",
            "x:y",
            "con.txt",
            "PRN",
            "Lpt9.log",
            "COM¹",
            "foo.",
            "a /b",
            "\0",
            "a?",
            "a|b",
            "./",
        ] {
            assert!(normalize(name).is_err(), "{name}");
        }
        assert_eq!(normalize(r"./资料\文档.txt").unwrap(), "资料/文档.txt");
        assert!(normalize(&"a/".repeat(129)).is_err());
    }

    #[test]
    fn rejects_conflicts_and_oversized_entries() {
        let mut c = Catalog::default();
        let p = Progress::default();
        c.add("folder/name", false, Some(1), &p).unwrap();
        for name in ["FOLDER/Name", "folder", "folder/name/child"] {
            assert!(c.add(name, false, Some(1), &p).is_err());
        }
        assert!(c.add("large", false, Some(MAX_BYTES), &p).is_err());
        assert!(p.account(MAX_BYTES as usize + 1).is_err());
    }
}
