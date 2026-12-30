use super::{Job, PasswordRequired, ordinary_mode, volumes};
use crate::{MAX_BYTES, MAX_ENTRIES, Progress, guard::normalize};
use anyhow::{Context, Result, ensure};
use std::io::{self, Read, Seek, Write};
use std::{fs::File, path::Path};

impl Job<'_> {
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
            self.extract_entry(&entry, &mut input)?;
        }
        Ok(())
    }

    pub(super) fn seven(&mut self, mut source: impl Read + Seek) -> Result<()> {
        use sevenz_rust2::{Archive, BlockDecoder, Password};
        let password = self
            .options
            .password
            .map(Password::from)
            .unwrap_or_else(Password::empty);
        let meta = Archive::read_with_memory_limit(&mut source, &password, 256 * 1024)?;
        ensure!(meta.files.len() <= MAX_ENTRIES, "超过 10 万条目上限");
        let mut blocks = vec![false; meta.blocks.len()];
        let mut indices = Vec::with_capacity(meta.files.len());
        for (i, e) in meta.files.iter().enumerate() {
            self.progress.check()?;
            ensure!(
                !e.is_anti_item && e.windows_attributes & 0x400 == 0,
                "不支持删除标记或链接"
            );
            if e.windows_attributes & 0x8000 != 0 {
                ordinary_mode(e.windows_attributes >> 16)?;
            }
            ensure!(!e.is_directory || !e.has_stream, "7Z 目录不能包含数据流");
            ensure!(e.has_stream || e.size == 0, "7Z 缺少文件数据流");
            if e.is_directory && matches!(e.name.as_str(), "." | "./" | ".\\") {
                indices.push(None);
                continue;
            }
            let entry = self
                .catalog
                .add(&e.name, e.is_directory, Some(e.size), self.progress)?;
            if e.has_stream {
                let block = meta.stream_map.file_block_index[i].context("7Z 缺少压缩块")?;
                blocks[block] |= self.selected(&entry.name);
            }
            indices.push(Some(self.entries.len()));
            self.entries.push(entry);
        }
        if self.list {
            return Ok(());
        }
        // An independent block can be omitted. Within a selected solid block,
        // consume every substream once, including unselected history and CRCs.
        let mut total = 0;
        for (i, file) in meta.files.iter().enumerate() {
            self.progress.check()?;
            // An empty file can occur between substreams in an encrypted
            // solid block. It needs neither a decoder nor a password.
            if !file.has_stream {
                let Some(index) = indices[i].take() else {
                    continue;
                };
                let entry = self.entries[index].clone();
                if self.selected(&entry.name) {
                    self.writer(&entry.name, entry.directory, entry.size)?;
                }
            } else if meta.stream_map.file_block_index[i].is_some_and(|b| blocks[b]) {
                if self.options.password.is_none() && meta.is_file_encrypted(i) {
                    return Err(PasswordRequired.into());
                }
                total += file.size; // All streams were counted by Catalog above.
            }
        }
        self.progress.set_total(total);
        for (block, wanted) in blocks.iter().enumerate() {
            self.progress.check()?;
            if !wanted {
                continue;
            }
            let mut index = meta.stream_map.block_first_file_index[block];
            let decoder = BlockDecoder::new(1, block, &meta, &password, &mut source);
            decoder.for_each_entries(&mut |_, reader| {
                let entry = indices[index];
                index += 1;
                if let Some(entry) = entry {
                    self.extract_entry(&self.entries[entry].clone(), reader)
                        .map_err(|err| io::Error::other(format!("{err:#}")))?;
                }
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
        let subset =
            self.options.selected.is_some() && !archives.iter().any(rars::Archive::is_solid);
        for member in rars::volume_members(&archives)? {
            let m = member.meta;
            ensure!(!m.is_split_before && !m.is_split_after, "RAR 分卷不完整");
            ensure!(!m.is_redirection, "不支持 RAR 链接");
            match m.attr_source() {
                AttrSource::Unix => ordinary_mode(m.file_attr as u32)?,
                AttrSource::Dos => ensure!(m.file_attr & 0x400 == 0, "不支持重解析点"),
                _ => (),
            }
            let name = std::str::from_utf8(m.name_bytes())?;
            let entry =
                self.catalog
                    .add(name, m.is_directory, Some(m.unpacked_size), self.progress)?;
            if !self.list
                && self.options.password.is_none()
                && m.is_encrypted
                && (!subset || self.selected(&entry.name))
            {
                return Err(PasswordRequired.into());
            }
            self.entries.push(entry);
        }
        if !self.list {
            // Preserve solid history and cancellation accounting in one session.
            // For independent members let rars skip unselected compressed data.
            let selected = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| (subset && self.selected(&e.name)).then_some(i))
                .collect::<std::collections::HashSet<_>>();
            self.progress.set_total(
                self.entries
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !subset || selected.contains(i))
                    .filter_map(|(_, e)| e.size)
                    .sum(),
            );
            let mut seen = 0;
            let mut open =
                |index: usize, m: &rars::ExtractedEntryMeta| -> rars::Result<Box<dyn Write>> {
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
                    seen += 1;
                    let inner = self
                        .writer(&name, m.is_directory, self.entries[index].size)
                        .map_err(io::Error::other)?;
                    Ok(Box::new(Metered {
                        inner,
                        progress: self.progress.clone(),
                    }))
                };
            if subset {
                use rars::extract_engine::{VolumeSet, walk_selected_volumes};
                walk_selected_volumes(
                    VolumeSet::Opened(&archives),
                    options,
                    &selected,
                    &mut open,
                    &mut |_, _| Err(io::Error::other("不支持 RAR 链接").into()),
                )?;
            } else {
                let mut index = 0;
                rars::extract_volumes_to_with_options(&archives, options, |m| {
                    let result = open(index, m);
                    index += 1;
                    result
                })?;
            }
            ensure!(
                seen == if subset {
                    selected.len()
                } else {
                    self.entries.len()
                },
                "RAR 数据不完整"
            );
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
