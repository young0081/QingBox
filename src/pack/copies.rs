//! ZIP transformations are always new copies. No source update and no password recovery.
use super::{Traversal, checked_name};
use crate::{
    BLOCK, MAX_ENTRIES, Progress, Stage,
    archive::{ordinary_mode, zone},
    guard::{Catalog, normalize},
    transfer,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};

#[derive(Default)]
pub struct ZipPlan {
    /// Rebuild the central directory from complete local entries. No payload repair.
    pub rebuild: bool,
    pub remove: Vec<String>,
    pub rename: Vec<(String, String)>,
    pub add: Vec<PathBuf>,
}

struct Checked<'a> {
    input: &'a mut dyn Read,
    crc: crc32fast::Hasher,
}
impl Read for Checked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.input.read(buf)?;
        self.crc.update(&buf[..n]);
        Ok(n)
    }
}

fn append<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    entry: &crate::Entry,
    input: &mut dyn Read,
    progress: &Progress,
    buffer: &mut [u8],
) -> Result<()> {
    let opts = SimpleFileOptions::default();
    if entry.directory {
        writer.add_directory(format!("{}/", entry.name), opts)?;
    } else {
        writer.start_file(
            &entry.name,
            opts.compression_method(zip::CompressionMethod::Deflated)
                .compression_level(Some(3))
                .large_file(entry.size.is_some_and(|s| s >= 4_000_000_000)),
        )?;
        transfer(input, writer, entry.size, progress, buffer)?;
    }
    Ok(())
}

fn under(name: &str, base: &str) -> bool {
    name == base || name.strip_prefix(base).is_some_and(|s| s.starts_with('/'))
}

pub fn copy_zip(source: &Path, target: &Path, plan: &ZipPlan, progress: &Progress) -> Result<u64> {
    progress.check()?;
    ensure!(
        checked_name(target)?.to_ascii_lowercase().ends_with(".zip"),
        "副本需要 .zip 扩展名"
    );
    ensure!(!target.try_exists()?, "副本名称已经存在");
    ensure!(
        source
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("zip")),
        "仅处理单个普通 ZIP"
    );
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    for path in &plan.add {
        ensure!(
            !parent.starts_with(path.canonicalize()?),
            "副本不能放入待添加目录"
        );
    }
    let mut changes = Vec::new();
    for prefix in &plan.remove {
        changes.push((normalize(prefix)?, None));
    }
    for (from, to) in &plan.rename {
        changes.push((normalize(from)?, Some(normalize(to)?)));
    }
    ensure!(
        !plan.rebuild || (changes.is_empty() && plan.add.is_empty()),
        "重建目录时不支持同时修改内容"
    );
    ensure!(changes.len() <= 1024, "一次最多修改 1024 个路径");
    let stamp = zone::read(source)?;
    let stage = Stage::new(&parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(stage.path())?;
    let input = File::open(source)?;
    let mut buffer = vec![0; BLOCK];
    let mut traversal = Traversal {
        guard: Catalog::default(),
        progress,
    };
    let mut found = HashSet::new();
    let mut writer = ZipWriter::new(BufWriter::with_capacity(BLOCK, tmp.as_file_mut()));
    if plan.rebuild {
        let mut input = BufReader::with_capacity(BLOCK, input);
        // Only contiguous, complete local records are accepted. Never search bytes for
        // signatures after an error and never publish a partially decoded file.
        loop {
            progress.check()?;
            if input.fill_buf()?.is_empty() {
                break;
            }
            let Some(mut local) = zip::read::read_zipfile_from_stream(&mut input)
                .context("ZIP 本地记录不完整或不支持")?
            else {
                break;
            };
            ensure!(!local.encrypted(), "不支持重建加密 ZIP");
            let name = local.name()?.into_owned();
            let dir = local.is_dir();
            let len = local.size();
            ensure!(!dir || len == 0, "目录含有数据");
            let crc = local.crc32();
            let entry = traversal.guard.add(&name, dir, Some(len), progress)?;
            let mut checked = Checked {
                input: &mut local,
                crc: crc32fast::Hasher::new(),
            };
            append(&mut writer, &entry, &mut checked, progress, &mut buffer)?;
            ensure!(
                checked.crc.finalize() == crc,
                "本地记录 CRC 不匹配，无法重建"
            );
        }
        ensure!(progress.entries() > 0, "找不到完整的本地记录");
    } else {
        let mut archive = zip::ZipArchive::new(crate::zip_io::ZipReader::new(input))?;
        ensure!(
            !archive.has_duplicate_names() && archive.len() <= MAX_ENTRIES,
            "ZIP 目录重复或过大"
        );
        let mut original = Catalog::default();
        let metadata = Progress::default();
        for i in 0..archive.len() {
            progress.check()?;
            let m = archive.by_index_data(i)?;
            ensure!(!m.encrypted(), "加密 ZIP 不支持另存编辑");
            ensure!(
                !m.is_symlink() && m.external_attributes() & 0x400 == 0,
                "不支持链接或重解析点"
            );
            ordinary_mode(m.unix_mode().unwrap_or_default())?;
            let dir = m.is_dir();
            let size = m.size();
            ensure!(!dir || size == 0, "目录含有文件内容");
            let entry = original.add(&m.name()?, dir, Some(size), &metadata)?;
            let mut next = Some(entry.name.clone());
            for (from, to) in &changes {
                if under(&entry.name, from) {
                    ensure!(next.as_deref() == Some(&entry.name), "存在重叠的修改范围");
                    found.insert(from);
                    next = to
                        .as_ref()
                        .map(|new| format!("{new}{}", &entry.name[from.len()..]));
                }
            }
            let Some(name) = next else { continue };
            let entry = traversal.guard.add(&name, dir, Some(size), progress)?;
            let mut member = archive.by_index(i)?;
            append(&mut writer, &entry, &mut member, progress, &mut buffer)?;
        }
        ensure!(
            found.len() == changes.len(),
            "修改清单包含不存在或重复的路径"
        );
        traversal.walk(&plan.add, &mut |entry, source| {
            if let Some(mut file) = source {
                append(&mut writer, &entry, &mut file, progress, &mut buffer)
            } else {
                append(&mut writer, &entry, &mut io::empty(), progress, &mut buffer)
            }
        })?;
    }
    writer.finish()?.flush()?;
    if let Some(id) = stamp {
        zone::stamp(tmp.path(), id)?;
    }
    tmp.as_file().sync_all()?;
    progress.check()?;
    tmp.persist_noclobber(target).context("副本未能提交")?;
    Ok(progress.entries())
}
