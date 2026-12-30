mod copies;
mod output;
use crate::{
    BLOCK, Entry, Progress,
    guard::{Catalog, normalize},
    transfer,
};
use anyhow::{Context, Result, ensure};
pub use copies::{ZipPlan, copy_zip};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn checked_name(path: &Path) -> Result<&str> {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .context("无法处理根目录或非 Unicode 名称")?;
    ensure!(normalize(name)? == name, "不支持此文件名");
    Ok(name)
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum PackFormat {
    #[default]
    Zip,
    ZipStandard,
    ZipStore,
    Seven,
    Tar,
    TarGz,
    TarZst,
}

impl PackFormat {
    pub const ALL: [Self; 7] = [
        Self::Zip,
        Self::ZipStandard,
        Self::ZipStore,
        Self::Seven,
        Self::Tar,
        Self::TarGz,
        Self::TarZst,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP · 快速",
            Self::ZipStandard => "ZIP · 标准",
            Self::ZipStore => "ZIP · 仅存储",
            Self::Seven => "7Z",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
            Self::TarZst => "TAR.ZST",
        }
    }

    pub fn is_zip(self) -> bool {
        matches!(self, Self::Zip | Self::ZipStandard | Self::ZipStore)
    }

    pub fn supports_password(self) -> bool {
        self.is_zip() || self == Self::Seven
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Zip | Self::ZipStandard | Self::ZipStore => ".zip",
            Self::Seven => ".7z",
            Self::Tar => ".tar",
            Self::TarGz => ".tar.gz",
            Self::TarZst => ".tar.zst",
        }
    }
}
// Estimate the quick ZIP size from directory metadata without opening each file.
// Never traverse links or spend an unbounded time scanning a large directory tree.
fn folder_bytes(dir: &Path, progress: &Progress, left: &mut usize, depth: usize) -> Option<u64> {
    if depth >= 128 || progress.cancelled() {
        return None;
    }
    let meta = fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() || !ordinary(&meta) {
        return None;
    }
    let mut total = 0u64;
    for item in fs::read_dir(dir).ok()? {
        *left = left.checked_sub(1)?;
        if progress.cancelled() {
            return None;
        }
        let item = item.ok()?;
        let meta = item.metadata().ok()?;
        if !ordinary(&meta) {
            return None;
        }
        total = total.checked_add(if meta.is_dir() {
            folder_bytes(&item.path(), progress, left, depth + 1)?
        } else {
            meta.len()
        })?;
    }
    Some(total)
}

fn ordinary(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_file() || meta.is_dir()
}

/// Quick action: keep the directory's entire name, including any dots.
/// The normal staged writer still checks for races at publication time.
pub fn zip_folder(folder: &Path, strict: bool, progress: &Progress) -> Result<PathBuf> {
    let name = checked_name(folder)?;
    ensure!(folder.is_dir(), "请选择一个要压缩的文件夹");
    for n in 1..=10_000 {
        progress.check()?;
        let file = if n == 1 {
            format!("{name}.zip")
        } else {
            format!("{name} ({n}).zip")
        };
        let dest = folder.with_file_name(file);
        if !crate::archive::publish::occupied(&dest)? {
            let mut left = crate::MAX_ENTRIES;
            if let Some(total) = folder_bytes(folder, progress, &mut left, 0) {
                progress.set_total(total);
            }
            create_zip(&[folder.to_owned()], &dest, progress)?;
            return Ok(dest);
        }
        ensure!(!strict, "已有同名文件或文件夹，已停止压缩");
    }
    anyhow::bail!("同名压缩包过多，请使用「用轻匣压缩」指定其他名称")
}

pub fn create_zip(inputs: &[PathBuf], output: &Path, progress: &Progress) -> Result<()> {
    create_archive(inputs, output, PackFormat::Zip, progress)
}

/// 各种输出格式共用源路径检查、临时文件、取消和无覆盖提交。
pub fn create_archive(
    inputs: &[PathBuf],
    output: &Path,
    format: PackFormat,
    progress: &Progress,
) -> Result<()> {
    create_archive_with_password(inputs, output, format, progress, None)
}

/// ZIP 保护文件内容，7Z 同时保护文件名。
pub fn create_archive_with_password(
    inputs: &[PathBuf],
    output: &Path,
    format: PackFormat,
    progress: &Progress,
    password: Option<&str>,
) -> Result<()> {
    create_with_options(inputs, output, format, progress, password, None).map(|_| ())
}

/// Optional byte volumes share one seekable stream. Returns the published archive or first part.
pub fn create_with_options(
    inputs: &[PathBuf],
    output: &Path,
    format: PackFormat,
    progress: &Progress,
    password: Option<&str>,
    split_bytes: Option<u64>,
) -> Result<PathBuf> {
    progress.check()?;
    if split_bytes.is_some() {
        ensure!(format.supports_password(), "仅 ZIP 和 7Z 支持字节分卷");
        ensure!(
            checked_name(output)?
                .to_ascii_lowercase()
                .ends_with(format.suffix()),
            "分卷输出名称必须以 {} 结尾",
            format.suffix()
        );
    }
    if let Some(password) = password {
        ensure!(format.supports_password(), "仅 ZIP 和 7Z 支持设置密码");
        ensure!(!password.is_empty(), "密码不能为空");
    }
    ensure!(!inputs.is_empty(), "请选择要压缩的文件或文件夹");
    ensure!(!output.try_exists()?, "文件已存在，请更改压缩包名称");
    checked_name(output)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dest = parent.canonicalize().context("保存目录不可用")?;
    for src in inputs {
        let original = src.canonicalize().context("无法访问要压缩的文件")?;
        ensure!(
            !dest.starts_with(&original),
            "请将压缩包存到源文件夹以外的位置"
        );
    }
    let mut tmp = output::Output::new(&dest, output, split_bytes, progress)?;
    {
        let writer = BufWriter::with_capacity(BLOCK, &mut tmp);
        let mut traversal = Traversal {
            guard: Catalog::default(),
            progress,
        };
        match format {
            PackFormat::Zip | PackFormat::ZipStandard | PackFormat::ZipStore => {
                let mut out = ZipWriter::new(writer);
                let mut buf = vec![0; BLOCK];
                let options = zip::write::FileOptions::<()>::default();
                let options = if format == PackFormat::ZipStore {
                    options.compression_method(zip::CompressionMethod::Stored)
                } else {
                    options
                        .compression_method(zip::CompressionMethod::Deflated)
                        .compression_level(Some(if format == PackFormat::ZipStandard {
                            6
                        } else {
                            3
                        }))
                };
                let options = if let Some(password) = password {
                    options.with_aes_encryption(zip::AesMode::Aes256, password)
                } else {
                    options
                };
                let mut has_file = false;
                traversal.walk(inputs, &mut |entry, file| {
                    if let Some(mut file) = file {
                        has_file = true;
                        out.start_file(
                            &entry.name,
                            options.large_file(entry.size.unwrap_or(0) >= 4_000_000_000),
                        )?;
                        transfer(&mut file, &mut out, entry.size, progress, &mut buf)?;
                    } else {
                        out.add_directory(
                            format!("{}/", entry.name),
                            SimpleFileOptions::default(),
                        )?;
                    }
                    Ok(())
                })?;
                ensure!(
                    password.is_none() || has_file,
                    "仅含空目录，未找到可加密的文件"
                );
                out.finish()?.flush()?;
            }
            PackFormat::Seven => {
                use sevenz_rust2::{ArchiveEntry, ArchiveWriter, encoder_options::Lzma2Options};
                let mut out = ArchiveWriter::new(writer)?;
                let cipher = password.map(|password| {
                    sevenz_rust2::encoder_options::AesEncoderOptions::new(
                        sevenz_rust2::Password::from(password),
                    )
                });
                let mut methods = Vec::new();
                if let Some(cipher) = cipher {
                    methods.push(cipher.into());
                }
                methods.push(Lzma2Options::from_level(2).into());
                out.set_content_methods(methods);
                out.set_encrypt_header(password.is_some());
                let mut has_file = false;
                traversal.walk(inputs, &mut |entry, file| {
                    has_file |= file.is_some();
                    let info = if entry.directory {
                        ArchiveEntry::new_directory(&entry.name)
                    } else {
                        ArchiveEntry::new_file(&entry.name)
                    };
                    let size = entry.size.unwrap_or_default();
                    let reader = file.filter(|_| size > 0).map(|file| MeteredFile {
                        file,
                        progress,
                        remaining: size,
                    });
                    let added = out.push_archive_entry(info, reader)?;
                    ensure!(size == added.size, "写入过程中源文件大小变化");
                    Ok(())
                })?;
                ensure!(
                    has_file || password.is_none(),
                    "仅含空目录，未找到可加密的文件"
                );
                out.finish()?.flush()?;
            }
            PackFormat::Tar => traversal.tar(inputs, writer)?.flush()?,
            PackFormat::TarGz => {
                let gz = flate2::write::GzEncoder::new(writer, flate2::Compression::new(3));
                traversal.tar(inputs, gz)?.finish()?.flush()?;
            }
            PackFormat::TarZst => {
                let mut zst = zstd::stream::write::Encoder::new(writer, 3)?;
                zst.include_checksum(true)?;
                traversal.tar(inputs, zst)?.finish()?.flush()?;
            }
        }
    }
    tmp.publish(output, progress)
}

struct MeteredFile<'a> {
    file: File,
    progress: &'a Progress,
    remaining: u64,
}

impl Read for MeteredFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.check()?;
        let n = self.file.read(buf)?;
        if n as u64 > self.remaining || (n == 0 && !buf.is_empty() && self.remaining > 0) {
            return Err(io::Error::other("压缩过程中源文件大小变化"));
        }
        self.remaining -= n as u64;
        self.progress.account(n)?;
        Ok(n)
    }
}

struct Traversal<'a> {
    guard: Catalog,
    progress: &'a Progress,
}

type Append<'a> = dyn FnMut(Entry, Option<File>) -> Result<()> + 'a;

impl Traversal<'_> {
    fn tar<W: Write>(&mut self, inputs: &[PathBuf], writer: W) -> Result<W> {
        let mut out = tar::Builder::new(writer);
        let progress = self.progress;
        self.walk(inputs, &mut |entry, file| {
            let mut header = tar::Header::new_gnu();
            let size = entry.size.unwrap_or_default();
            header.set_size(size);
            // Windows tar 按系统代码页处理普通 GNU 名称，PAX path 明确用 UTF-8。
            let path = if !entry.name.is_ascii() || entry.name.len() > 100 {
                out.append_pax_extensions([("path", entry.name.as_bytes())])?;
                format!("PaxFile-{}", progress.entries())
            } else {
                entry.name
            };
            if let Some(file) = file {
                header.set_mode(0o644);
                header.set_entry_type(tar::EntryType::Regular);
                out.append_data(
                    &mut header,
                    &path,
                    MeteredFile {
                        file,
                        progress,
                        remaining: size,
                    },
                )?;
            } else {
                header.set_mode(0o755);
                header.set_entry_type(tar::EntryType::Directory);
                out.append_data(&mut header, &path, io::empty())?;
            }
            Ok(())
        })?;
        Ok(out.into_inner()?)
    }

    fn walk(&mut self, inputs: &[PathBuf], append: &mut Append<'_>) -> Result<()> {
        for path in inputs {
            self.add(path, checked_name(path)?.to_owned(), append)?;
        }
        Ok(())
    }

    fn add(&mut self, path: &Path, name: String, append: &mut Append<'_>) -> Result<()> {
        self.progress.check()?;
        let meta = fs::symlink_metadata(path)?;
        ensure!(ordinary(&meta), "请移除链接、重解析点或特殊文件：{name}");
        let size = if meta.is_dir() { 0 } else { meta.len() };
        let entry = self
            .guard
            .add(&name, meta.is_dir(), Some(size), self.progress)?;
        let file = if meta.is_dir() {
            None
        } else {
            Some(File::open(path).with_context(|| format!("无法读取 {name}"))?)
        };
        append(entry, file).with_context(|| format!("压缩 {name} 失败"))?;
        if meta.is_dir() {
            for child in fs::read_dir(path)? {
                let file = child?.path();
                self.add(&file, format!("{name}/{}", checked_name(&file)?), append)?;
            }
        }
        Ok(())
    }
}
