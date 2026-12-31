use super::{
    ArchivePage, Desktop, Mode, PackPage, PasswordUse, ReadTask,
    art::*,
    listing::Column,
    theme::{colors, palette},
    window::{CAPTION, rail_width},
};
use eframe::egui::{
    self, Align2, CentralPanel, Context, Frame, Modal, Rect, RichText, ScrollArea, Stroke,
    StrokeKind, TextEdit, Ui, UiBuilder, pos2, vec2,
};
use qingbox::{PackFormat, ZipEncoding};
use std::path::Path;

pub(super) fn bytes(n: u64) -> String {
    let mut size = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB"] {
        if size < 1024. || unit == "GiB" {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.;
    }
    String::new()
}

const ENCODINGS: [(ZipEncoding, &str); 5] = [
    (ZipEncoding::Standard, "标准"),
    (ZipEncoding::Utf8, "UTF-8"),
    (ZipEncoding::Gbk, "简体 · GBK"),
    (ZipEncoding::Big5, "繁体 · Big5"),
    (ZipEncoding::ShiftJis, "日文 · Shift-JIS"),
];

pub(super) fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl super::Running {
    pub(super) fn throughput(&self) -> String {
        let elapsed = self.started.elapsed().as_secs_f64();
        let n = self.progress.bytes();
        if elapsed < 0.4 || n == 0 {
            return bytes(n);
        }
        let rate = (n as f64 / elapsed) as u64;
        let mut result = format!("{}   {}/s", bytes(n), bytes(rate));
        if let Some(total) = self.total.or_else(|| self.progress.total_bytes())
            && total > n
            && rate > 0
        {
            let seconds = (total - n).div_ceil(rate);
            if seconds >= 60 {
                result.push_str(&format!("   约 {} 分 {} 秒", seconds / 60, seconds % 60));
            } else {
                result.push_str(&format!("   约 {seconds} 秒"));
            }
        }
        result
    }
}

impl Desktop {
    pub(super) fn render(&mut self, ctx: &Context) {
        let pal = palette(ctx.style().visuals.dark_mode);
        CentralPanel::default()
            .frame(Frame::NONE.fill(pal.base))
            .show(ctx, |ui| {
                let bounds = ui.max_rect();
                let (w, h) = (bounds.width(), bounds.height());
                let left = rail_width(w);
                self.navigation(ui, left, h);
                let empty = match self.mode {
                    Mode::Extract => self.archive.report.is_none(),
                    Mode::Batch => self.batch.items.is_empty(),
                    Mode::Pack => self.pack.inputs.is_empty(),
                };
                let show_status = !empty || self.running.is_some() || !self.status.is_empty();
                let bottom = h - if show_status { 74. } else { 0. };
                let work = xy(left, CAPTION, w - left, bottom - CAPTION - 72.);
                ui.add_enabled_ui(self.running.is_none(), |ui| {
                    if empty {
                        self.empty(ui, work);
                    } else if self.mode == Mode::Batch {
                        self.batch_table(ui, work);
                    } else {
                        self.table(ui, work);
                    }
                    self.destination(ui, left, w, bottom - 36.);
                });
                if show_status {
                    self.footer(ui, left, w, h);
                }
            });
        #[cfg(windows)]
        if let Some(menu) = &mut self.menu {
            if menu.show(ctx) {
                self.menu = None;
            }
            return;
        }
        if self.edit.is_some() {
            self.copy_dialog(ctx);
        } else if self.cleanup.is_some() {
            self.cleanup_popup(ctx);
        } else if self.inspector.is_some() {
            self.inspect_popup(ctx);
        } else if self.settings.is_some() {
            self.settings_popup(ctx);
        } else if self.password_dialog.is_some() {
            self.password_popup(ctx);
        } else if self.help || self.error.is_some() {
            self.popup(ctx);
        }
    }

    fn empty(&mut self, ui: &mut Ui, r: Rect) {
        let pal = colors(ui);
        let extract = self.mode != Mode::Pack;
        let over = ui.is_enabled() && ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let p = ui.painter().clone();
        if over {
            p.rect_filled(r.shrink(10.), 8, pal.selected);
            p.rect_stroke(
                r.shrink(10.),
                8,
                Stroke::new(1.5, pal.accent),
                StrokeKind::Inside,
            );
        }
        let c = r.center();
        let size = (r.height() * 0.398).clamp(114., 190.);
        let y = c.y + size / 2. - 57.;
        let art = center(c.x, y - size / 2. - 6., size, size);
        archive_shadow(&p, art, ui.visuals().dark_mode);
        draw_image(&p, &self.art.cover, art);
        let (heading, note, action) = match self.mode {
            Mode::Extract => (
                "将压缩包拖到这里",
                "支持 ZIP、7Z、RAR、TAR、CAB 等格式",
                "选择压缩包",
            ),
            Mode::Batch => (
                "拖入多个压缩包",
                "每个包解压到独立文件夹，遇到错误会继续下一项",
                "添加压缩包",
            ),
            Mode::Pack => (
                "拖入文件或文件夹",
                "可创建 ZIP、7Z、TAR、TAR.GZ 和 TAR.ZST",
                "添加文件",
            ),
        };
        let heading = if over {
            "松开以添加文件"
        } else {
            heading
        };
        let width = p
            .layout_no_wrap(heading.to_owned(), title(22.), pal.ink)
            .size()
            .x;
        label(&p, c.x - width / 2., y, heading, title(22.), pal.ink);
        p.text(
            pos2(c.x, y + 34.),
            Align2::CENTER_CENTER,
            note,
            font(14.),
            pal.muted,
        );
        let by = y + 98.;
        let main = if extract {
            center(c.x, by, 164., 42.)
        } else {
            center(c.x - 74., by, 134., 42.)
        };
        if button(
            ui,
            main,
            action,
            Some(if extract { Icon::Folder } else { Icon::Plus }),
            Style::Primary,
        ) {
            self.choose(false);
        }
        if !extract
            && button(
                ui,
                center(c.x + 74., by, 138., 42.),
                "添加文件夹",
                Some(Icon::Folder),
                Style::Outline,
            )
        {
            self.choose(true);
        }
    }

    fn table(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter().clone();
        let pal = colors(ui);
        let (l, t, right) = (r.left() + 18., r.top(), r.right() - 16.);
        let extract = self.mode == Mode::Extract;
        let y = t + 31.;
        if extract {
            if let Some(source) = &self.archive.source {
                icon(&p, pos2(l + 10., y), Icon::Archive, pal.accent);
                clipped(
                    ui,
                    xy(l + 30., y - 16., right - l - 461., 32.),
                    &filename(source),
                    title(16.),
                    pal.ink,
                );
            }
            let tree = self.archive.folder.is_some();
            if button(
                ui,
                xy(right - 425., y - 17., 73., 34.),
                if tree { "全部" } else { "目录" },
                Some(if tree { Icon::Stack } else { Icon::Folder }),
                Style::Flat,
            ) {
                self.archive.browse((!tree).then(String::new));
            }
            let search = xy(right - 344., y - 17., 156., 34.);
            self.archive.search(ui, search);
            if button_with_hint(
                ui,
                xy(right - 176., y - 17., 115., 34.),
                "检查完整性",
                Some(Icon::Check),
                Style::Outline,
                "读取整个压缩包，检查能否正常解码，并核对格式提供的校验值。\n不受搜索或勾选范围影响，不会解压到磁盘。",
            ) {
                self.execute(true);
            }
        } else {
            label(&p, l + 2., y, "待压缩项目", title(16.), pal.ink);
            if self.pack.format.supports_password()
                && let Some(n) = choose_value(
                    ui,
                    xy(right - 452., y - 16., 139., 32.),
                    "split",
                    self.pack.split_mib,
                    &[
                        (0, "不分卷"),
                        (1, "每卷 1 MiB"),
                        (10, "每卷 10 MiB"),
                        (100, "每卷 100 MiB"),
                        (500, "每卷 500 MiB"),
                        (700, "每卷 700 MiB"),
                        (1024, "每卷 1 GiB"),
                        (2048, "每卷 2 GiB"),
                        (4095, "每卷 4095 MiB"),
                    ],
                )
            {
                self.pack.split_mib = n;
                self.reset_result();
            }
            if button(
                ui,
                xy(right - 302., y - 17., 104., 34.),
                "添加文件",
                Some(Icon::Plus),
                Style::Outline,
            ) {
                self.choose(false);
            }
            if button(
                ui,
                xy(right - 188., y - 17., 126., 34.),
                "添加文件夹",
                Some(Icon::Folder),
                Style::Outline,
            ) {
                self.choose(true);
            }
        }
        if button(
            ui,
            xy(right - 54., y - 17., 54., 34.),
            "清空",
            None,
            Style::Flat,
        ) {
            if extract {
                self.archive = ArchivePage::default();
            } else {
                self.pack = PackPage {
                    format: self.prefs.format,
                    ..Default::default()
                };
            }
            self.reset_result();
            return;
        }
        let extra = if extract && self.archive.folder.is_some() {
            self.archive.breadcrumbs(ui, l, t + 76., right);
            34.
        } else {
            0.
        };
        let t = t + extra;
        let count = if extract {
            self.archive.visible.len()
        } else {
            self.pack.inputs.len()
        };
        p.rect_filled(xy(r.left(), t + 62., r.width(), 33.), 0, pal.raised);
        let heading = if extract {
            if self.archive.folder.is_some() && self.archive.query.is_empty() {
                format!("名称  ({count})")
            } else {
                format!("包内路径  ({count})")
            }
        } else {
            format!("源路径  ({count})")
        };
        let middle = t + 78.;
        if extract {
            let mut all = count != 0
                && self.archive.selected.len() >= count
                && self.archive.visible.iter().all(|i| self.archive.picked(*i));
            if count != 0
                && ui
                    .place(
                        center(l + 9., middle, 20., 24.),
                        egui::Checkbox::without_text(&mut all),
                    )
                    .on_hover_text("选择或取消当前列表中的所有项")
                    .changed()
            {
                self.archive.select_visible(all);
                self.reset_result();
            }
            self.archive.sort_heading(
                ui,
                xy(l + 26., middle - 15., 139., 30.),
                Column::Path,
                &heading,
            );
            self.archive.sort_heading(
                ui,
                xy(right - 56., middle - 15., 56., 30.),
                Column::Size,
                "大小",
            );
            if !self.archive.selected.is_empty()
                && button(
                    ui,
                    xy(l + 166., middle - 14., 80., 28.),
                    "清除选择",
                    None,
                    Style::Flat,
                )
            {
                self.archive.selected.clear();
                self.reset_result();
            }
            if self
                .archive
                .report
                .as_ref()
                .is_some_and(|r| r.format == "ZIP")
            {
                label(&p, right - 272., middle, "文件名编码", font(13.), pal.muted);
                if let Some(enc) = choose_value(
                    ui,
                    xy(right - 195., middle - 13., 130., 26.),
                    "encoding",
                    self.archive.encoding,
                    &ENCODINGS,
                ) {
                    self.read(ReadTask::List(enc));
                }
            }
        } else {
            label(&p, l, middle, &heading, font(13.), pal.muted);
            if self.pack.format.supports_password()
                && ui
                    .place(
                        xy(right - 406., middle - 13., 136., 26.),
                        egui::Checkbox::new(
                            &mut self.pack.encrypted,
                            RichText::new("设置密码").size(13.).color(pal.ink),
                        ),
                    )
                    .on_hover_text(if self.pack.format.is_seven() {
                        "7Z 使用 AES-256 加密内容和文件名"
                    } else {
                        "ZIP 使用 AES-256 加密文件内容，文件名可见"
                    })
                    .changed()
            {
                self.reset_result();
            }
            label(&p, right - 259., middle, "压缩格式", font(13.), pal.muted);
            if let Some(format) = choose_value(
                ui,
                xy(right - 195., middle - 13., 130., 26.),
                "format",
                self.pack.format,
                &PackFormat::ALL.map(|item| (item, item.label())),
            ) {
                self.pack.set_format(format);
                self.reset_result();
            }
        }
        if !extract {
            p.text(
                pos2(right - 10., middle),
                Align2::RIGHT_CENTER,
                "操作",
                font(13.),
                pal.muted,
            );
        }
        let area = xy(
            r.left() + 3.,
            t + 96.,
            r.width() - 6.,
            r.height() - 104. - extra,
        );
        if count == 0 {
            let note = if self.archive.query.is_empty() {
                "压缩包内没有文件"
            } else {
                "没有匹配的路径"
            };
            p.text(
                area.center(),
                Align2::CENTER_CENTER,
                note,
                font(14.),
                pal.muted,
            );
            return;
        }
        let mut remove = None;
        let mut toggle = None;
        let mut enter = None;
        let mut task = None;
        let mut only = None;
        let mut edit = None;
        let mut list = ui.new_child(UiBuilder::new().max_rect(area));
        list.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical()
            .id_salt((
                "files",
                extract,
                &self.archive.query,
                &self.archive.source,
                &self.archive.folder,
                self.archive.sort,
            ))
            .auto_shrink([false, false])
            .show_rows(&mut list, 36., count, |ui, range| {
                for row in range {
                    let (r, resp) = ui
                        .allocate_exact_size(vec2(ui.available_width(), 36.), egui::Sense::hover());
                    let p = ui.painter().clone();
                    let y = r.center().y;
                    if resp.hovered() {
                        p.rect_filled(r, 5, pal.hover);
                    }
                    if extract {
                        let Some(report) = self.archive.report.as_ref() else {
                            continue;
                        };
                        let index = self.archive.visible[row];
                        let item = &report.entries[index];
                        let folder = self.archive.folders.get(&index);
                        let directory = folder.is_some() || item.directory;
                        let path = folder.map(|f| f.path.as_str()).unwrap_or(&item.name);
                        let tree = self.archive.folder.is_some() && self.archive.query.is_empty();
                        let name = if tree {
                            path.rsplit('/').next().unwrap_or(path)
                        } else {
                            path
                        };
                        let mut picked = self.archive.picked(index);
                        if picked {
                            p.rect_filled(r, 4, pal.selected);
                        }
                        let checkbox = ui.place(
                            center(l + 9., y, 20., 24.),
                            egui::Checkbox::without_text(&mut picked),
                        );
                        let row_pick = ui.interact(
                            r.with_min_x(l + 23.),
                            ui.id().with(("pick", index, &self.archive.folder)),
                            egui::Sense::click_and_drag(),
                        );
                        if checkbox.changed() {
                            toggle = Some((index, picked));
                        } else if row_pick.clicked() && tree && directory {
                            enter = Some(path.to_owned());
                        } else if row_pick.clicked()
                            && self.archive.last_pick.is_some_and(|(last, when)| {
                                last == index && ui.input(|i| i.time) - when <= 0.4
                            })
                        {
                            self.archive.last_pick = None;
                            // Reverse the preceding single-click toggle on a preview.
                            toggle = Some((index, !picked));
                            if directory {
                                enter = Some(path.to_owned());
                            } else {
                                task = Some(ReadTask::Inspect(index));
                            }
                        } else if row_pick.clicked() {
                            self.archive.last_pick = Some((index, ui.input(|i| i.time)));
                            toggle = Some((index, !picked));
                        }
                        #[cfg(windows)]
                        if !directory && row_pick.drag_started_by(egui::PointerButton::Primary) {
                            task = Some(ReadTask::Drag(index));
                        }
                        if row_pick.secondary_clicked() {
                            // Capture the event position. Windows may deliver PointerGone in
                            // the same frame when the cursor crosses a window boundary.
                            self.archive.context_at = row_pick
                                .interact_pointer_pos()
                                .or_else(|| ui.input(|i| i.pointer.interact_pos()));
                        }
                        let at = self.archive.context_at.unwrap_or(egui::pos2(l + 130., y));
                        egui::Popup::context_menu(&row_pick)
                            .at_position(at)
                            .show(|ui| {
                                ui.set_min_width(136.);
                                if ui
                                    .button(if directory {
                                        "进入目录"
                                    } else {
                                        "只读预览"
                                    })
                                    .clicked()
                                {
                                    if directory {
                                        enter = Some(path.to_owned());
                                    } else {
                                        task = Some(ReadTask::Inspect(index));
                                    }
                                    ui.close();
                                }
                                if ui.button("仅解压此项").clicked() {
                                    only = Some(index);
                                    task = Some(ReadTask::Extract);
                                    ui.close();
                                }
                                if ui
                                    .button(if picked {
                                        "取消选择"
                                    } else {
                                        "勾选此项"
                                    })
                                    .clicked()
                                {
                                    toggle = Some((index, !picked));
                                    ui.close();
                                }
                                if report.format == "ZIP"
                                    && self.archive.encoding == ZipEncoding::Standard
                                    && self.archive.source.as_ref().is_some_and(|p| {
                                        p.extension().is_some_and(|s| s.eq_ignore_ascii_case("zip"))
                                    })
                                    && ui.button("编辑 ZIP 副本…").clicked()
                                {
                                    edit = Some(super::modify::Edit::for_path(path.to_owned()));
                                    ui.close();
                                }
                                if ui.button("复制包内路径").clicked() {
                                    ui.ctx().copy_text(path.to_owned());
                                    ui.close();
                                }
                            });
                        if row_pick.has_focus() {
                            p.rect_stroke(r, 4, Stroke::new(1., pal.accent), StrokeKind::Inside);
                        }
                        let (glyph, tint) = if directory {
                            (Icon::Folder, pal.warning)
                        } else {
                            (file_icon(name), pal.accent)
                        };
                        icon(&p, pos2(l + 38., y), glyph, tint);
                        clipped(
                            ui,
                            xy(l + 57., y - 16., right - l - 184., 32.),
                            name,
                            font(14.),
                            pal.ink,
                        );
                        let size = if directory {
                            "文件夹".into()
                        } else {
                            item.size.map(bytes).unwrap_or_else(|| "—".into())
                        };
                        p.text(
                            pos2(right - 10., y),
                            Align2::RIGHT_CENTER,
                            size,
                            font(13.),
                            pal.muted,
                        );
                    } else {
                        let path = &self.pack.inputs[row];
                        let folder = path.is_dir();
                        icon(
                            &p,
                            pos2(l + 9., y),
                            if folder {
                                Icon::Folder
                            } else {
                                file_icon(&filename(path))
                            },
                            pal.accent,
                        );
                        clipped(
                            ui,
                            xy(l + 28., y - 16., right - l - 102., 32.),
                            &path.to_string_lossy(),
                            font(14.),
                            pal.ink,
                        );
                        if button(
                            ui,
                            xy(right - 50., y - 15., 50., 30.),
                            "移除",
                            None,
                            Style::Flat,
                        ) {
                            remove = Some(row);
                        }
                    }
                }
            });
        if let Some((index, picked)) = toggle {
            self.archive.toggle(index, picked);
            self.reset_result();
        }
        if let Some(folder) = enter {
            self.archive.browse(Some(folder));
        }
        if let Some(index) = only {
            self.archive.selected.clear();
            self.archive.toggle(index, true);
        }
        if let Some(draft) = edit {
            self.edit = Some(draft);
        }
        if let Some(request) = task {
            self.read(request);
        }
        if let Some(row) = remove {
            self.pack.inputs.remove(row);
            if self.pack.inputs.is_empty() {
                self.pack.target = None;
            }
            self.reset_result();
        }
    }

    fn destination(&mut self, ui: &mut Ui, left: f32, w: f32, y: f32) {
        let p = ui.painter().clone();
        let pal = colors(ui);
        let extract = self.mode != Mode::Pack;
        let batch = self.mode == Mode::Batch;
        let custom = batch && self.batch.parent.is_some();
        let x = left + 22.;
        p.hline(left..=w, y - 36., Stroke::new(1., pal.line));
        icon(&p, pos2(x + 8., y), Icon::Folder, pal.muted);
        label(
            &p,
            x + 29.,
            y,
            if extract { "解压到" } else { "保存到" },
            font(14.),
            pal.ink,
        );
        let right = w - 110. - if custom { 90. } else { 0. };
        let path = self.finished.as_ref().or_else(|| {
            if batch {
                self.batch.parent.as_ref()
            } else if extract {
                self.archive
                    .preview
                    .as_ref()
                    .or(self.archive.parent.as_ref())
            } else {
                self.pack.target.as_ref()
            }
        });
        let hint = if batch && self.batch.here {
            if self.prefs.strict {
                "各压缩包所在目录，重名时停止此包"
            } else {
                "各压缩包所在目录，同名项自动编号"
            }
        } else if batch {
            "各压缩包所在目录，分别新建文件夹"
        } else if extract {
            "压缩包所在目录，自动新建文件夹"
        } else {
            "首个源文件所在目录"
        };
        let mut text = path.map(|p| p.to_string_lossy()).unwrap_or(hint.into());
        if !extract && self.finished.is_none() && self.pack.split_mib > 0 && path.is_some() {
            text.to_mut().push_str(".001");
        }
        clipped(
            ui,
            xy(x + 88., y - 16., right - x - 96., 32.),
            &text,
            font(13.),
            pal.muted,
        );
        if custom
            && button(
                ui,
                xy(w - 196., y - 17., 90., 34.),
                "各自目录",
                None,
                Style::Flat,
            )
        {
            self.batch.parent = None;
        }
        if button(
            ui,
            xy(w - 94., y - 17., 72., 34.),
            "更改",
            None,
            Style::Outline,
        ) {
            self.change_target();
        }
    }

    fn footer(&mut self, ui: &mut Ui, left: f32, w: f32, h: f32) {
        let pal = colors(ui);
        let p = ui.painter().clone();
        let y = h - 37.;
        p.hline(left..=w, h - 74., Stroke::new(1., pal.line));
        if self.mode == Mode::Batch && (self.running.is_none() || self.batch.active.is_some()) {
            self.batch_footer(ui, left, w, h);
            return;
        }
        let extract = self.mode == Mode::Extract;
        let main = xy(w - 172., y - 21., 144., 42.);
        if let Some(job) = &self.running {
            let label = if job.progress.cancelled() {
                "正在取消"
            } else {
                job.label
            };
            let n = job.progress.bytes();
            let status = format!(
                "{}    {} 项    {}",
                label,
                job.progress.entries(),
                job.throughput()
            );
            ui.place(
                xy(left + 22., y - 11., 22., 22.),
                egui::Spinner::new().color(pal.accent),
            );
            clipped(
                ui,
                xy(left + 58., y - 16., w - left - 242., 32.),
                &status,
                font(14.),
                pal.muted,
            );
            if let Some(total) = job
                .total
                .or_else(|| job.progress.total_bytes())
                .filter(|v| *v > 0)
            {
                p.rect_filled(
                    xy(
                        left,
                        h - 74.,
                        (w - left) * (n as f32 / total as f32).min(1.),
                        3.,
                    ),
                    1,
                    pal.accent,
                );
            }
            if button(ui, main, "取消", None, Style::Outline) {
                job.progress.cancel();
            }
            return;
        }
        let done = self.finished.is_some();
        let status = if !self.status.is_empty() {
            self.status.clone()
        } else if extract {
            if let Some(r) = &self.archive.report {
                let size = self
                    .archive
                    .size
                    .map(|n| format!("    {}", bytes(n)))
                    .unwrap_or_default();
                let chosen = self.archive.selected.len();
                if chosen > 0 {
                    format!("{}    已选 {} / {} 项", r.format, chosen, r.entries.len())
                } else {
                    format!("{}    共 {} 项{}", r.format, r.entries.len(), size)
                }
            } else {
                "等待选择压缩包".into()
            }
        } else if self.pack.inputs.is_empty() {
            "等待添加文件".into()
        } else {
            format!(
                "{}    已添加 {} 项",
                self.pack.format.label(),
                self.pack.inputs.len()
            )
        };
        let color = if self.status.contains("失败") {
            pal.error
        } else if self.ready() {
            pal.accent
        } else {
            pal.muted
        };
        p.circle_filled(pos2(left + 28., y), 3.5, color);
        clipped(
            ui,
            xy(
                left + 42.,
                y - 16.,
                w - left - if done { 330. } else { 230. },
                32.,
            ),
            &status,
            font(14.),
            pal.muted,
        );
        if let Some(output) = &self.finished {
            if button(ui, main, "打开目录", Some(Icon::Folder), Style::Primary) {
                let folder = if extract && output.is_dir() {
                    output.as_path()
                } else {
                    output.parent().unwrap_or(output)
                };
                let folder = folder.to_owned();
                self.open_directory(&folder);
            }
        } else {
            let label = if extract {
                if !self.archive.selected.is_empty() {
                    "解压所选"
                } else if self.ready() {
                    "全部解压"
                } else {
                    "开始解压"
                }
            } else {
                if self.pack.encrypted {
                    "加密压缩"
                } else {
                    "开始压缩"
                }
            };
            let style = if self.ready() {
                Style::Primary
            } else {
                Style::Disabled
            };
            if button(
                ui,
                main,
                label,
                Some(if extract { Icon::Down } else { Icon::Archive }),
                style,
            ) {
                self.execute(false);
            }
        }
        if done
            && button(
                ui,
                xy(w - 274., y - 20., 92., 40.),
                "下一次",
                None,
                Style::Flat,
            )
        {
            if extract {
                self.archive = ArchivePage::default();
            } else {
                self.pack = PackPage::default();
            }
            self.reset_result();
        }
    }

    pub(super) fn open_directory(&mut self, folder: &Path) {
        #[cfg(windows)]
        let result = qingbox_windows::show_folder(folder);
        #[cfg(not(windows))]
        let result = std::process::Command::new("xdg-open").arg(folder).spawn();
        if let Err(e) = result {
            self.error = Some(format!("无法打开目录\n{e}"));
        }
    }

    fn password_popup(&mut self, ctx: &Context) {
        let Some(dialog) = self.password_dialog.as_mut() else {
            return;
        };
        let pal = palette(ctx.style().visuals.dark_mode);
        let creating = dialog.purpose == PasswordUse::Create;
        let popup = dialog_shell("password", pal).show(ctx, |ui| {
            ui.set_width(364.);
            ui.spacing_mut().item_spacing.y = 13.;
            let title_text = if creating {
                if self.pack.format.is_seven() {
                    "设置 7Z 密码"
                } else {
                    "设置 ZIP 密码"
                }
            } else {
                "输入压缩包密码"
            };
            ui.label(RichText::new(title_text).font(title(19.)).color(pal.ink));
            if let PasswordUse::Batch(index) = dialog.purpose {
                ui.add(egui::Label::new(filename(&self.batch.items[index].source)).truncate());
            }
            if creating {
                ui.label(
                    RichText::new(if self.pack.format.is_seven() {
                        "AES-256 加密文件内容和文件名。\n请妥善保管密码，轻匣不会保存。"
                    } else {
                        "AES-256 加密文件内容，文件名仍可见。\n请妥善保管密码，轻匣不会保存。"
                    })
                    .color(pal.muted),
                );
            } else if dialog.retry {
                ui.label(RichText::new("密码不正确或文件已损坏，请检查后重试。").color(pal.error));
            } else {
                ui.label(RichText::new("密码仅用于当前压缩包，不保存到磁盘。").color(pal.muted));
            }
            let mut edit = TextEdit::singleline(&mut *dialog.draft)
                .id_salt("password-draft")
                .password(true)
                .font(font(16.))
                .hint_text(RichText::new("密码").color(pal.muted))
                .desired_width(364.)
                .margin(8.)
                .show(ui);
            edit.state.clear_undoer();
            edit.state.store(ctx, edit.response.id);
            if !dialog.focused {
                edit.response.request_focus();
                dialog.focused = true;
            }
            if creating {
                let mut repeat = TextEdit::singleline(&mut *dialog.repeat)
                    .id_salt("password-confirm")
                    .password(true)
                    .font(font(16.))
                    .hint_text(RichText::new("再次输入密码").color(pal.muted))
                    .desired_width(364.)
                    .margin(8.)
                    .show(ui);
                repeat.state.clear_undoer();
                repeat.state.store(ctx, repeat.response.id);
                if !dialog.repeat.is_empty() && dialog.repeat != dialog.draft {
                    ui.label(RichText::new("两次输入的密码不一致").color(pal.error));
                }
            }
            let (rect, _) = ui.allocate_exact_size(vec2(364., 40.), egui::Sense::hover());
            let cancel = button(
                ui,
                xy(rect.left(), rect.top(), 114., 40.),
                "取消",
                None,
                Style::Outline,
            );
            let ready = !dialog.draft.is_empty() && (!creating || dialog.draft == dialog.repeat);
            let submit = button(
                ui,
                xy(rect.left() + 126., rect.top(), 238., 40.),
                if creating {
                    "创建加密 ZIP"
                } else {
                    "继续"
                },
                None,
                if ready {
                    Style::Primary
                } else {
                    Style::Disabled
                },
            );
            (
                cancel,
                ready && (submit || ctx.input(|i| i.key_pressed(egui::Key::Enter))),
            )
        });
        let purpose = dialog.purpose;
        if popup.should_close() || popup.inner.0 {
            self.password_dialog = None;
            if purpose == PasswordUse::Read && self.archive.report.is_none() {
                self.archive = ArchivePage::default();
            }
        } else if popup.inner.1 {
            self.submit_password();
        }
    }

    pub(super) fn submit_password(&mut self) {
        if let Some(dialog) = self.password_dialog.take() {
            let password = dialog.draft;
            match dialog.purpose {
                PasswordUse::Read => {
                    self.archive.password = password;
                    if let Some(task) = self.archive.pending {
                        self.read(task);
                    }
                }
                PasswordUse::Batch(i) => self.batch_one(i, Some(password)),
                PasswordUse::Create => self.pack_files(Some(password)),
            }
        }
    }

    fn popup(&mut self, ctx: &Context) {
        let pal = palette(ctx.style().visuals.dark_mode);
        let mut retry = None;
        let mut rebuild = false;
        let popup = dialog_shell("info", pal).show(ctx, |ui| {
            ui.set_width(428.);
            ui.spacing_mut().item_spacing.y = 12.;
            if let Some(message) = &self.error {
                ui.label(RichText::new("无法完成操作").font(title(19.)).color(pal.error));
                ScrollArea::vertical().max_height(190.).show(ui,|ui| {
                    ui.label(message);
                });
                let legacy_zip = self.mode == Mode::Extract
                    && self.archive.report.is_none()
                    && matches!(self.archive.pending,Some(ReadTask::List(_)))
                    && self.archive.source.as_ref().is_some_and(|p|p.extension()
                        .is_some_and(|ext|ext.eq_ignore_ascii_case("zip")));
                if legacy_zip {
                    rebuild=ui.button("尝试重建 ZIP 目录并另存…").on_hover_text("只处理本地记录完整的未加密 ZIP，原件保持不变。").clicked();
                    ui.label("旧 ZIP 的文件名无法读取时，可换用其他编码重试。");
                    ui.horizontal_wrapped(|ui| {
                        for (encoding, name) in ENCODINGS {
                            if ui.button(name).clicked() {retry = Some(encoding);}
                        }
                    });
                }
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("轻匣使用帮助").font(title(18.)));
                    ui.label(RichText::new(env!("CARGO_PKG_VERSION")).size(13.).color(pal.muted));
                });
                ScrollArea::vertical().max_height(216.).show(ui,|ui| {
                    for (topic,content) in [
                        ("查看和解压","点击路径或大小排序，点击文件行勾选。搜索只筛选清单，未勾选时会解压整包。「检查完整性」会读取整包，不会解压到磁盘。"),
                        ("浏览与预览","点「目录」逐层浏览。双击文件只读预览，右键可单独解压。按住鼠标拖出单个文件，待准备完成后松开。"),
                        ("分卷和批量","分卷放在同一目录，打开 .7z.001、.zip.001 或 RAR 首卷。多选会进入队列，坏包和加密包可稍后单独处理。"),
                        ("创建与保护","ZIP 只保护内容，7Z 同时加密文件名。分卷从 .001 开始。每包最多 10 万项、64 GiB、512 卷。请只处理可信文件。"),
                    ] {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.;
                            ui.label(RichText::new(topic).font(title(14.)));
                            ui.label(RichText::new(content).color(pal.muted).size(13.));
                        });
                    }
                });
                ui.separator();
                ui.label(RichText::new("Ctrl+1 / 2 / 3  切换模式      Ctrl+O  打开      Ctrl+F  搜索").color(pal.accent).size(13.));
                ui.label(RichText::new("Enter  开始        Esc  取消或停止队列        F1  帮助").color(pal.accent).size(13.));
            }
            let (rect,_) = ui.allocate_exact_size(vec2(428.,38.),egui::Sense::hover());
            button(ui,rect,"知道了",None,Style::Primary)
        });
        if rebuild {
            self.save_zip_copy(qingbox::ZipPlan {
                rebuild: true,
                ..Default::default()
            });
        } else if let Some(encoding) = retry {
            self.error = None;
            self.read(ReadTask::List(encoding));
        } else if popup.should_close() || popup.inner {
            self.help = false;
            self.error = None;
        }
    }
}

fn choose_value<T: Copy + PartialEq>(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    current: T,
    items: &[(T, &str)],
) -> Option<T> {
    let pal = colors(ui);
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.spacing_mut().interact_size.y = 24.;
    child.style_mut().visuals.widgets.inactive.weak_bg_fill = pal.raised;
    let mut value = current;
    let caption = items.iter().find(|(v, _)| *v == current)?.1;
    egui::ComboBox::from_id_salt(id)
        .width(rect.width())
        .selected_text(RichText::new(caption).size(13.).color(pal.accent))
        .show_ui(&mut child, |ui| {
            for &(item, text) in items {
                ui.selectable_value(&mut value, item, text);
            }
        });
    (value != current).then_some(value)
}

pub(super) fn dialog_shell(name: &str, pal: &super::theme::Palette) -> Modal {
    let id = egui::Id::new(name);
    Modal::new(id)
        .area(Modal::default_area(id).order(egui::Order::Middle))
        .backdrop_color(egui::Color32::from_black_alpha(120))
        .frame(
            Frame::new()
                .fill(pal.raised)
                .stroke(Stroke::new(1., pal.border))
                .corner_radius(10)
                .inner_margin(24),
        )
}

fn archive_shadow(p: &egui::Painter, art: Rect, dark: bool) {
    let radius = art.width() * 0.46;
    let at = art.center() + vec2(0., art.height() * 0.305);
    for i in 0..16 {
        let f = (i as f32 + 1.) / 16.;
        p.add(egui::Shape::ellipse_filled(
            at,
            vec2(radius, radius * 0.21) * f.sqrt(),
            egui::Color32::from_black_alpha(if dark { 9 } else { 3 }),
        ));
    }
}
