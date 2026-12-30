use super::{Job, PasswordRequired, ZipEncoding, ordinary_mode, volumes};
use crate::{MAX_BYTES, MAX_ENTRIES, Progress, guard::normalize};
use anyhow::{Context, Result, ensure};
use std::io::{self, Read, Seek, Write};
use std::{fs::File, path::Path};

impl Job<'_> {
    pub(super) fn zip(&mut self, source: impl Read + Seek) -> Result<()> {
        let mut archive = zip::ZipArchive::new(source)?;
        ensure!(archive.len() <= MAX_ENTRIES, "超过 10 万条目上限");
        ensure!(!archive.has_duplicate_names(), "ZIP 存在重复文件名");
        if !self.list
            && self.options.selected.is_none()
            && let Some(n) = archive
                .decompressed_size()
                .and_then(|n| u64::try_from(n).ok())
        {
            self.progress.set_total(n);
        }
        let parallel = archive.len() >= 256
            && self.root.is_some()
            && self.options.selected.is_none_or(|s| s.len() >= 256);
        let mut pending = None;
        for i in 0..archive.len() {
            let meta = archive.by_index_data(i)?;
            let encrypted = meta.encrypted();
            ensure!(
                !meta.is_symlink() && meta.external_attributes() & 0x400 == 0,
                "不支持链接或重解析点"
            );
            ordinary_mode(meta.unix_mode().unwrap_or_default())?;
            // ZIP 通用标志第 11 位明确指定 UTF-8，旧代码页只适用于未标记的文件名。
            let encoding = match self.options.encoding {
                ZipEncoding::Standard => None,
                ZipEncoding::Utf8 => Some(encoding_rs::UTF_8),
                ZipEncoding::Gbk => Some(encoding_rs::GBK),
                ZipEncoding::Big5 => Some(encoding_rs::BIG5),
                ZipEncoding::ShiftJis => Some(encoding_rs::SHIFT_JIS),
            };
            let name = if let Some(encoding) = encoding
                && meta.flags().as_u16() & (1 << 11) == 0
            {
                encoding
                    .decode_without_bom_handling_and_without_replacement(meta.name_raw())
                    .context("文件名无法按此编码读取，请改用其他编码")?
                    .into_owned()
            } else {
                meta.name()?.into_owned()
            };
            // 某些双字节字符的尾字节恰为 0x5C，需在解码后判断目录分隔符。
            let directory = name.ends_with(['/', '\\']);
            let size = meta.size();
            ensure!(!directory || size == 0, "目录不能包含文件数据");
            if directory && matches!(name.as_str(), "." | "./" | ".\\") {
                continue;
            }
            let entry = self
                .catalog
                .add(&name, directory, Some(size), self.progress)?;
            if !self.list && self.selected(&entry.name) {
                if directory {
                    self.writer(&entry.name, true, Some(size))?;
                } else {
                    let mut input = if encrypted {
                        let pass = self.options.password.ok_or(PasswordRequired)?;
                        archive.by_index_decrypt(i, pass.as_bytes())?
                    } else {
                        archive.by_index(i)?
                    };
                    if parallel && size <= super::small::LIMIT {
                        let target = self
                            .prepare(&entry.name, false, Some(size))?
                            .context("未找到解压路径")?;
                        let mut contents = Vec::with_capacity(size as usize);
                        crate::transfer(
                            &mut input,
                            &mut contents,
                            Some(size),
                            self.progress,
                            &mut self.buffer,
                        )
                        .with_context(|| format!("读取 {} 失败", entry.name))?;
                        if pending.is_none() {
                            pending = Some(super::small::Writes::new(self.progress, self.zone)?);
                        }
                        if let Some(queue) = &mut pending {
                            queue.send(target, contents)?;
                        }
                    } else {
                        let mut output = self.writer(&entry.name, false, Some(size))?;
                        crate::transfer(
                            &mut input,
                            &mut output,
                            Some(size),
                            self.progress,
                            &mut self.buffer,
                        )
                        .with_context(|| format!("读取或写入 {} 失败", entry.name))?;
                    }
                }
            }
            self.entries.push(entry);
        }
        if let Some(mut queue) = pending {
            queue.finish()?;
        }
        Ok(())
    }

    pub(super) fn cab(&mut self, header: &[u8], mut source: impl Read + Seek) -> Result<()> {
        ensure!(header.len() >= 36, "CAB 文件头不完整");
        let flags = u16::from_le_bytes([header[30], header[31]]);
        ensure!(flags & 3 == 0, "暂不支持跨卷 CAB，请使用单卷文件");
        let size = u32::from_le_bytes(header[8..12].try_into()?) as u64;
        ensure!(
            size >= 36 && size <= source.seek(io::SeekFrom::End(0))?,
            "CAB 文件不完整"
        );
        source.rewind()?;
        let mut cab = cab::Cabinet::new(source)?;
        ensure!(cab.cabinet_set_index() == 0, "暂不支持跨卷 CAB");
        // 先校验整张名称表，避免后端按名字查找时命中重复条目。
        let mut pending = Vec::new();
        for folder in cab.folder_entries() {
            ensure!(
                !matches!(folder.compression_type(), cab::CompressionType::Quantum(..)),
                "暂不支持 Quantum 压缩的 CAB"
            );
            for file in folder.file_entries() {
                let raw = file.name();
                ensure!(!raw.contains('\u{fffd}'), "CAB 文件名编码无法识别");
                let size = Some(u64::from(file.uncompressed_size()));
                let entry = self.catalog.add(raw, false, size, self.progress)?;
                if !self.list && self.selected(&entry.name) {
                    pending.push((raw.to_owned(), self.entries.len()));
                }
                self.entries.push(entry);
            }
        }
        for (raw, index) in pending {
            self.progress.check()?;
            let entry = self.entries[index].clone();
            let mut input = cab.read_file(&raw)?;
            let mut output = self.writer(&entry.name, false, entry.size)?;
            crate::transfer(
                &mut input,
                &mut output,
                entry.size,
                self.progress,
                &mut self.buffer,
            )
            .with_context(|| format!("读取或写入 {} 失败", entry.name))?;
        }
        Ok(())
    }

    pub(super) fn seven(&mut self, source: impl Read + Seek) -> Result<()> {
        use sevenz_rust2::{ArchiveReader, Password};
        let mut archive = ArchiveReader::new_with_memory_limit(
            source,
            self.options
                .password
                .map(Password::from)
                .unwrap_or_else(Password::empty),
            256 * 1024,
        )?;
        let meta = archive.archive();
        ensure!(meta.files.len() <= MAX_ENTRIES, "超过 10 万条目上限");
        for (i, e) in meta.files.iter().enumerate() {
            self.progress.check()?;
            if !self.list && self.options.password.is_none() && meta.is_file_encrypted(i) {
                return Err(PasswordRequired.into());
            }
            ensure!(
                !e.is_anti_item && e.windows_attributes & 0x400 == 0,
                "不支持删除标记或链接"
            );
            if e.windows_attributes & 0x8000 != 0 {
                ordinary_mode(e.windows_attributes >> 16)?;
            }
            if self.list {
                self.visit(&e.name, e.is_directory, Some(e.size), &mut io::empty())?;
            }
        }
        if !self.list {
            if let Some(n) = meta
                .files
                .iter()
                .try_fold(0u64, |sum, f| sum.checked_add(f.size))
            {
                self.progress.set_total(n);
            }
            archive.for_each_entries(|e, reader| {
                self.visit(&e.name, e.is_directory, Some(e.size), reader)
                    .map_err(|err| io::Error::other(format!("{err:#}")))?;
                Ok(true)
            })?;
        }
        Ok(())
    }

    pub(super) fn rar(
        &mut self,
        path: &Path,
        source: impl Read + Seek + Send + 'static,
    ) -> Result<()> {
        use rars::{ArchiveReadOptions, ArchiveReader, AttrSource};
        let options =
            ArchiveReadOptions::with_optional_password(self.options.password.map(str::as_bytes))
                .with_max_header_count(2 * MAX_ENTRIES as u64 + 8)
                .with_max_header_bytes(128 << 20)
                .with_max_reader_workspace_bytes(384 << 20)
                .with_max_rar50_dictionary_bytes(256 << 20)
                .with_max_total_output_bytes(MAX_BYTES)
                .with_strict_member_sizes(true);
        let archive = ArchiveReader::read_reader_with_options(source, options)?;
        ensure!(
            archive.is_first_volume() != Some(false),
            "请打开 RAR 的第一卷"
        );
        let mut archives = vec![archive];
        while archives
            .last()
            .is_some_and(|a| a.has_next_volume() == Some(true))
        {
            self.progress.check()?;
            ensure!(archives.len() < volumes::MAX_PARTS, "RAR 分卷过多");
            let next = archives[0]
                .volume_path(path, archives.len())
                .context("无法确定下一卷的文件名")?;
            ensure!(next.parent() == path.parent(), "无效的分卷路径");
            volumes::safe_part(&next)?;
            if self.root.is_some() {
                self.zone = self.zone.max(super::zone::read(&next)?);
            }
            let file = io::BufReader::with_capacity(crate::BLOCK, File::open(next)?);
            let volume = ArchiveReader::read_reader_with_options(file, options)?;
            ensure!(volume.is_volume(), "RAR 后续文件不是分卷");
            archives.push(volume);
        }
        for member in rars::volume_members(&archives)? {
            let m = member.meta;
            if !self.list && self.options.password.is_none() && m.is_encrypted {
                return Err(PasswordRequired.into());
            }
            ensure!(!m.is_split_before && !m.is_split_after, "RAR 分卷不完整");
            ensure!(!m.is_redirection, "不支持 RAR 链接");
            match m.attr_source() {
                AttrSource::Unix => ordinary_mode(m.file_attr as u32)?,
                AttrSource::Dos => ensure!(m.file_attr & 0x400 == 0, "不支持重解析点"),
                _ => (),
            }
            let name = std::str::from_utf8(m.name_bytes())?;
            self.entries.push(self.catalog.add(
                name,
                m.is_directory,
                Some(m.unpacked_size),
                self.progress,
            )?);
        }
        if !self.list {
            // The catalog has already checked the sum against MAX_BYTES.
            self.progress
                .set_total(self.entries.iter().filter_map(|e| e.size).sum());
            // 在一次解码会话内依次写入，避免为每个固实文件重新解码前序数据。
            let mut index = 0;
            rars::extract_volumes_to_with_options(&archives, options, |m| {
                self.progress.check()?;
                let name = std::str::from_utf8(m.name_bytes()).map_err(io::Error::other)?;
                let name = normalize(name).map_err(io::Error::other)?;
                if !self
                    .entries
                    .get(index)
                    .is_some_and(|e| e.name == name && e.directory == m.is_directory)
                {
                    return Err(io::Error::other("RAR 条目顺序或名称不一致").into());
                }
                let size = self.entries[index].size;
                index += 1;
                let inner = self
                    .writer(&name, m.is_directory, size)
                    .map_err(io::Error::other)?;
                Ok(Box::new(Metered {
                    inner,
                    progress: self.progress.clone(),
                }))
            })?;
            ensure!(index == self.entries.len(), "RAR 数据不完整");
        }
        Ok(())
    }
}

pub(super) struct Metered {
    pub(super) inner: Box<dyn Write>,
    pub(super) progress: Progress,
}

impl Write for Metered {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.progress.account(buf.len())?;
        self.inner.write_all(buf)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
