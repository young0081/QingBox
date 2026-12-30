use crate::{
    BLOCK, Entry, Progress,
    guard::{Catalog, normalize},
    transfer,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
};
mod formats;
mod images;
mod names;
mod packages;
pub(crate) mod publish;
mod streams;
mod volumes;
mod zip_read;
pub(crate) mod zone;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum ZipEncoding {
    #[default]
    Standard,
    Utf8,
    Gbk,
    ShiftJis,
    Big5,
}

/// 密码仅用于本次读取。选集使用列表返回的完整规范路径，仅在解压时生效。
#[derive(Default, Clone, Copy)]
pub struct ReadOptions<'a> {
    pub password: Option<&'a str>,
    pub encoding: ZipEncoding,
    pub selected: Option<&'a HashSet<String>>,
}

#[derive(Debug)]
struct PasswordRequired;

impl std::fmt::Display for PasswordRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("此压缩包需要密码")
    }
}
impl std::error::Error for PasswordRequired {}

/// 通过后端错误类型识别可重试的密码请求，避免把文件名当作错误消息解析。
pub fn needs_password(error: &anyhow::Error) -> bool {
    error.is::<PasswordRequired>()
        || matches!(
            error.downcast_ref::<zip::result::ZipError>(),
            Some(zip::result::ZipError::InvalidPassword)
        )
        || matches!(
            error.downcast_ref::<sevenz_rust2::Error>(),
            Some(sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_))
        )
        || error.downcast_ref::<rars::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                rars::ErrorKind::PasswordRequired | rars::ErrorKind::BadPassword
            )
        })
}

#[derive(Clone, Copy)]
pub enum Action<'a> {
    List,
    Test,
    /// 只读取 selected 中的一项到内存，绝不启动外部程序。
    Preview,
    /// 选择父目录，结果始终位于其下的新目录中。
    Extract(&'a Path),
    ExtractStrict(&'a Path),
    Here(&'a Path, bool),
}

#[derive(Debug)]
pub struct Report {
    pub format: &'static str,
    pub entries: Vec<Entry>,
    pub output: Option<PathBuf>,
    pub preview: Option<Vec<u8>>,
}

pub fn intended_folder(input: &Path, parent: &Path, strict: bool) -> Result<PathBuf> {
    if strict {
        Ok(parent.join(base_name(input)?))
    } else {
        suggested_folder(input, parent)
    }
}

pub fn suggested_folder(input: &Path, parent: &Path) -> Result<PathBuf> {
    let base = base_name(input)?;
    for n in 1..=10_000 {
        let path = if n == 1 {
            parent.join(&base)
        } else {
            parent.join(format!("{base} ({n})"))
        };
        if !publish::occupied(&path)? {
            return Ok(path);
        }
    }
    bail!("同名目录过多，请更改位置")
}

fn base_name(input: &Path) -> Result<String> {
    normalize(names::folder_stem(input).context("无法读取文件名")?)
}

/// 从文件头识别常见容器。单流与压缩 TAR 另作区分。
pub fn process(input: &Path, action: Action<'_>, progress: &Progress) -> Result<Report> {
    process_with(input, action, progress, ReadOptions::default())
}

pub fn process_with(
    input: &Path,
    action: Action<'_>,
    progress: &Progress,
    mut options: ReadOptions<'_>,
) -> Result<Report> {
    progress.check()?;
    if matches!(action, Action::List | Action::Test) {
        options.selected = None;
    }
    ensure!(
        options.selected.is_none_or(|s| !s.is_empty()),
        "未选择任何条目"
    );
    if matches!(action, Action::Preview) {
        ensure!(
            options.selected.is_some_and(|s| s.len() == 1),
            "请只预览一个文件"
        );
    }
    let mut source = volumes::Parts::open(input, progress)?;
    let mut header = Vec::with_capacity(512);
    source.by_ref().take(512).read_to_end(&mut header)?;
    source.rewind()?;
    let magic = header.as_slice();
    let stage = match action {
        Action::Extract(parent) | Action::ExtractStrict(parent) | Action::Here(parent, _) => {
            Some(crate::Stage::new(parent).context("无法在选定位置创建临时目录")?)
        }
        _ => None,
    };
    let mut job = Job {
        preview: matches!(action, Action::Preview).then(Preview::default),
        list: matches!(action, Action::List),
        root: stage.as_ref().map(|s| s.path()),
        free: stage
            .as_ref()
            .map(|s| fs4::available_space(s.path()))
            .transpose()
            .context("无法查询目标磁盘空间")?,
        last_directory: PathBuf::new(),
        zone: if stage.is_some() {
            source.zone()?
        } else {
            None
        },
        progress,
        options,
        entries: Vec::new(),
        catalog: Catalog::default(),
        buffer: vec![0; BLOCK],
    };

    let iso = if input
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("iso"))
        || magic.starts_with(&[0; 64])
    {
        let mut volume = [0u8; 6];
        source.seek(io::SeekFrom::Start(32768))?;
        let found = source.read_exact(&mut volume).is_ok() && &volume[1..] == b"CD001";
        source.rewind()?;
        found
    } else {
        false
    };
    let buffered = |source| BufReader::with_capacity(BLOCK, source);
    let format = if iso {
        job.image(buffered(source), false)
            .context("ISO 9660 读取失败")?;
        "ISO"
    } else if atlas_wim::sniff(magic) {
        job.image(buffered(source), true).context("WIM 读取失败")?;
        "WIM"
    } else if magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"PK\x05\x06") {
        job.zip(source)
            .context("ZIP 读取失败，请确认文件和分卷完整")?;
        "ZIP"
    } else if magic.starts_with(b"!<arch>\n") {
        job.deb(buffered(source)).context("DEB 读取失败")?;
        "DEB"
    } else if magic.starts_with(b"\xed\xab\xee\xdb") {
        job.rpm(buffered(source)).context("RPM 载荷读取失败")?;
        "RPM"
    } else if matches!(magic.get(..6), Some(b"070701" | b"070702")) {
        job.cpio(buffered(source)).context("CPIO 读取失败")?;
        "CPIO"
    } else if matches!(magic.get(2..5), Some(b"-lh" | b"-lz")) && magic.get(6) == Some(&b'-') {
        job.lha(buffered(source)).context("LHA / LZH 读取失败")?;
        "LZH"
    } else if magic.starts_with(b"MSCF") {
        job.cab(magic, buffered(source))
            .context("CAB 读取失败，请检查文件完整性与压缩方式")?;
        "CAB"
    } else if magic.starts_with(b"7z\xBC\xAF\x27\x1C") {
        job.seven(BufReader::with_capacity(256 << 10, source))
            .context("7Z 读取失败，请确认密码正确、文件和分卷完整")?;
        "7Z"
    } else if magic.starts_with(b"Rar!\x1A\x07") {
        job.rar(input, buffered(source))
            .context("RAR 读取失败，请确认密码正确、文件和分卷完整")?;
        "RAR"
    } else {
        job.stream(input, magic, source)?
    };
    progress.check()?;
    if let Some(wanted) = options.selected {
        let found = job
            .entries
            .iter()
            .filter(|e| wanted.contains(&e.name))
            .count();
        ensure!(found == wanted.len(), "压缩包内容已变化，请重新打开后选择");
    }
    let output = match (stage.as_ref(), action) {
        (Some(stage), Action::Extract(parent) | Action::ExtractStrict(parent)) => {
            Some(publish::folder(
                stage.path(),
                input,
                parent,
                matches!(action, Action::ExtractStrict(_)),
            )?)
        }
        (Some(stage), Action::Here(parent, strict)) => {
            Some(publish::here(stage.path(), parent, strict, progress)?)
        }
        _ => None,
    };

    Ok(Report {
        format,
        entries: job.entries,
        preview: job.preview.map(|p| p.finish()).transpose()?,
        output,
    })
}

pub const PREVIEW_LIMIT: u64 = 8 << 20;

#[derive(Default, Clone)]
struct Preview(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl Preview {
    fn finish(self) -> Result<Vec<u8>> {
        Ok(std::mem::take(
            &mut *self.0.lock().map_err(|_| anyhow::anyhow!("预览被中断"))?,
        ))
    }
}

impl Write for Preview {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut bytes = self.0.lock().map_err(|_| io::Error::other("预览被中断"))?;
        if data.len() > PREVIEW_LIMIT as usize - bytes.len() {
            return Err(io::Error::other("仅支持预览 8 MiB 以内的文件"));
        }
        bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Job<'a> {
    preview: Option<Preview>,
    list: bool,
    root: Option<&'a Path>,
    last_directory: PathBuf,
    free: Option<u64>,
    zone: Option<u8>,
    progress: &'a Progress,
    options: ReadOptions<'a>,
    entries: Vec<Entry>,
    catalog: Catalog,
    buffer: Vec<u8>,
}

impl Job<'_> {
    fn selected(&self, name: &str) -> bool {
        self.options.selected.is_none_or(|s| s.contains(name))
    }

    fn visit(
        &mut self,
        name: &str,
        directory: bool,
        size: Option<u64>,
        input: &mut dyn Read,
    ) -> Result<()> {
        if directory && matches!(name, "." | "./" | ".\\") {
            return Ok(());
        }
        let entry = self.catalog.add(name, directory, size, self.progress)?;
        if !self.list {
            self.extract_entry(&entry, input)?;
        }
        self.entries.push(entry);
        Ok(())
    }

    fn extract_entry(&mut self, entry: &Entry, input: &mut dyn Read) -> Result<()> {
        let mut output = self.writer(&entry.name, entry.directory, entry.size)?;
        if !entry.directory {
            extract_stream(input, &mut output, entry, self.progress, &mut self.buffer)?;
        }
        Ok(())
    }

    fn writer(&mut self, name: &str, directory: bool, size: Option<u64>) -> Result<Box<dyn Write>> {
        if let Some(preview) = &self.preview
            && self.selected(name)
        {
            ensure!(!directory, "文件夹不能作为文件预览");
            ensure!(
                size.is_none_or(|s| s <= PREVIEW_LIMIT),
                "仅支持预览 8 MiB 以内的文件"
            );
            return Ok(Box::new(preview.clone()));
        }
        if let Some(path) = self.prepare(name, directory, size)? {
            return Ok(Box::new(create_staged(&path, self.zone)?));
        }
        Ok(Box::new(io::sink()))
    }

    fn prepare(
        &mut self,
        name: &str,
        directory: bool,
        size: Option<u64>,
    ) -> Result<Option<PathBuf>> {
        if let Some(root) = self.root
            && self.selected(name)
        {
            // 单次遍历按实际选择的输出扣减，不需要预先解码完整的压缩 TAR。
            if let (Some(free), Some(size)) = (&mut self.free, size) {
                *free = free
                    .checked_sub(size)
                    .context("目标磁盘空间不足，请更改解压位置")?;
            }
            let path = root.join(name);
            let parent = if directory {
                path.as_path()
            } else {
                path.parent().context("缺少父目录")?
            };
            // 归档通常按目录排列，只记住上次成功创建的目录，避免每个文件都访问父目录。
            if self.last_directory != parent {
                fs::create_dir_all(parent)?;
                self.last_directory = parent.to_owned();
            }
            if !directory {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }
}

fn extract_stream(
    input: &mut dyn Read,
    output: &mut dyn Write,
    entry: &Entry,
    progress: &Progress,
    buffer: &mut [u8],
) -> Result<()> {
    transfer(input, output, entry.size, progress, buffer)
        .and_then(|_| Ok(output.flush()?))
        .with_context(|| format!("读取或写入 {} 失败", entry.name))
}

fn create_staged(path: &Path, zone: Option<u8>) -> Result<File> {
    let file = File::create_new(path).context("无法创建文件，可能有同名项")?;
    if let Some(zone) = zone {
        zone::stamp(path, zone).context("目标磁盘无法保留下载安全标记，请选择支持该标记的磁盘")?;
    }
    Ok(file)
}

pub(crate) fn ordinary_mode(mode: u32) -> Result<()> {
    ensure!(
        matches!(mode & 0o170000, 0 | 0o040000 | 0o100000),
        "不支持链接或特殊文件"
    );
    Ok(())
}
