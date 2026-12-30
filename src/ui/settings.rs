use super::{Desktop, art::*, theme::palette, view::dialog_shell};
use eframe::egui::{self, Context, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use qingbox::PackFormat;
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Default, Clone, Copy)]
pub(super) struct Preferences {
    pub tree: bool,
    pub strict: bool,
    pub format: PackFormat,
}

impl Preferences {
    pub(super) fn load(path: &Path) -> Self {
        let mut value = Self::default();
        let mut text = String::new();
        let Ok(n) = fs::File::open(path).and_then(|f| f.take(513).read_to_string(&mut text)) else {
            return value;
        };
        if n > 512 {
            return value;
        }
        for line in text.lines() {
            match line {
                "view=tree" => value.tree = true,
                "conflict=stop" => value.strict = true,
                _ => {
                    if let Some(fmt) = line.strip_prefix("format=") {
                        value.format = PackFormat::ALL
                            .into_iter()
                            .find(|f| format!("{f:?}") == fmt)
                            .unwrap_or_default();
                    }
                }
            }
        }
        value
    }

    pub(super) fn save(self, path: &Path) -> io::Result<()> {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        writeln!(
            file,
            "view={}\nconflict={}\nformat={:?}",
            if self.tree { "tree" } else { "flat" },
            if self.strict { "stop" } else { "number" },
            self.format
        )?;
        file.flush()?;
        file.persist(path)?;
        Ok(())
    }
}

pub(super) struct Dialog {
    draft: Preferences,
    #[cfg(windows)]
    defaults: Option<anyhow::Result<()>>,
}

impl Dialog {
    pub(super) fn new(draft: Preferences) -> Self {
        Self {
            draft,
            #[cfg(windows)]
            defaults: None,
        }
    }
}

fn choice(ui: &mut Ui, rect: Rect, value: &mut bool, names: [&str; 2]) {
    let pal = super::theme::colors(ui);
    ui.painter().rect_filled(rect, 9, pal.base);
    let inner = rect.shrink(3.);
    for (i, name) in names.into_iter().enumerate() {
        let w = inner.width() * 0.5;
        let slot = xy(inner.left() + w * i as f32, inner.top(), w, inner.height());
        let selected = *value == (i == 1);
        if selected {
            ui.painter().rect_filled(slot, 6, pal.selected);
        }
        if button(
            ui,
            slot,
            name,
            None,
            if selected { Style::Active } else { Style::Flat },
        ) {
            *value = i == 1;
        }
    }
}

fn format_picker(ui: &mut Ui, rect: Rect, format: &mut PackFormat) {
    let pal = super::theme::colors(ui);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.spacing_mut().interact_size.y = rect.height();
    child.spacing_mut().button_padding.x = 14.;
    child.visuals_mut().widgets.inactive.corner_radius = 7.into();
    egui::ComboBox::from_id_salt("default-format")
        .width(rect.width())
        .selected_text(RichText::new(format.label()).font(font(14.)).color(pal.ink))
        .show_ui(&mut child, |ui| {
            ui.spacing_mut().interact_size.y = 24.;
            for fmt in PackFormat::ALL {
                ui.selectable_value(format, fmt, fmt.label());
            }
        });
}

impl Desktop {
    pub(super) fn cleanup_popup(&mut self, ctx: &Context) {
        let Some(plan) = &self.cleanup else {
            return;
        };
        let count = plan.count();
        let pal = palette(ctx.style().visuals.dark_mode);
        let mut cancel = false;
        let popup=dialog_shell("cleanup",pal).show(ctx,|ui|{
            ui.set_width(394.);
            ui.spacing_mut().item_spacing.y=14.;
            ui.label(RichText::new("临时文件").font(title(18.)));
            ui.label(if count==0{"没有发现可安全清理的中断任务。".into()}else{format!("找到 {count} 个已中断的轻匣任务。清理会永久删除这些暂存目录及内容，已完成的输出和原件将保留。")});
            ui.horizontal(|ui|{
                cancel=ui.button(if count==0{"关闭"}else{"保留"}).clicked();
                count>0 && ui.button("清理中断任务").clicked()
            }).inner
        });
        if popup.inner
            && let Some(plan) = self.cleanup.take()
        {
            self.start("正在清理暂存目录", move |progress| {
                Ok(super::Outcome::Cleaned(plan.discard(progress)?))
            });
        } else if cancel || popup.should_close() {
            self.cleanup = None;
        }
    }

    pub(super) fn settings_popup(&mut self, ctx: &Context) {
        let Some(dialog) = &mut self.settings else {
            return;
        };
        let draft = &mut dialog.draft;
        let pal = palette(ctx.style().visuals.dark_mode);
        let mut apply = false;
        let mut cancel = false;
        let mut scan = None;
        let size = ctx.content_rect().size();
        let width = (size.x - 56.).clamp(540., 652.);
        let height = (size.y - 72.).clamp(410., 516.);
        let popup = dialog_shell("settings", pal)
            .area(
                egui::Modal::default_area(egui::Id::new("settings"))
                    .order(egui::Order::Middle)
                    .anchor(egui::Align2::CENTER_CENTER, vec2(0., 8.)),
            )
            .frame(
                egui::Frame::new()
                    .fill(pal.base)
                    .corner_radius(16)
                    .stroke(Stroke::new(1., pal.border)),
            )
            .show(ctx, |ui| {
                let (bounds, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                let p = ui.painter().clone();
                let left = bounds.left() + 24.;
                let right = bounds.right() - 24.;
                let top = bounds.top();
                let header = if height < 480. { 58. } else { 66. };
                let footer = if height < 480. { 66. } else { 74. };
                let footer_y = bounds.bottom() - footer;
                let gap = 16.;
                let row_h = (height - header - footer - gap) / 5.;
                let title_y = top + header * 0.5;
                icon(&p, pos2(left + 10., title_y), Icon::Settings, pal.accent);
                label(&p, left + 31., title_y, "偏好设置", title(20.), pal.ink);
                let close = center(right - 10., title_y, 32., 32.);
                cancel = button_with_hint(ui, close, "", None, Style::Flat, "关闭设置  Esc");
                for d in [-5., 5.] {
                    p.line_segment(
                        [close.center() + vec2(-5., d), close.center() + vec2(5., -d)],
                        Stroke::new(1.5, pal.muted),
                    );
                }
                let group = |y, rows| {
                    let block = xy(left, y, right - left, row_h * rows as f32);
                    p.rect_filled(block, 11, pal.raised);
                    p.rect_stroke(block, 11, Stroke::new(1., pal.line), StrokeKind::Inside);
                    for i in 1..rows {
                        p.hline(
                            left + 18. ..=right - 18.,
                            y + i as f32 * row_h,
                            Stroke::new(1., pal.line),
                        );
                    }
                };
                group(top + header, 3);
                group(top + header + row_h * 3. + gap, 2);
                let row = |i: usize, name: &str, hint: &str, error: bool| {
                    let y = top + header + (i as f32 + 0.5) * row_h + if i >= 3 { gap } else { 0. };
                    label(&p, left + 18., y - 10., name, title(15.), pal.ink);
                    label(
                        &p,
                        left + 18.,
                        y + 11.,
                        hint,
                        font(12.5),
                        if error { pal.error } else { pal.muted },
                    );
                    center(right - 120., y, 204., 36.)
                };
                let view = row(0, "浏览方式", "选择打开压缩包时的文件视图", false);
                choice(ui, view, &mut draft.tree, ["全部路径", "按目录浏览"]);
                let conflict = row(1, "遇到同名项", "解压和快捷压缩时始终保留原件", false);
                choice(ui, conflict, &mut draft.strict, ["自动编号", "停止此包"]);
                let format = row(
                    2,
                    "默认压缩格式",
                    "用于新建压缩包，右键快捷压缩始终使用 ZIP",
                    false,
                );
                format_picker(ui, format, &mut draft.format);
                #[cfg(windows)]
                {
                    let (hint, failed) = match &dialog.defaults {
                        None => ("在 Windows 中选择由轻匣打开的文件格式", false),
                        Some(Ok(())) => ("在系统设置中选择格式，找不到时搜索 QingBox", false),
                        Some(Err(_)) => ("未能打开设置，将鼠标悬停在按钮上查看原因", true),
                    };
                    let defaults = row(3, "默认应用", hint, failed);
                    let reason = match &dialog.defaults {
                        Some(Err(err)) => format!("{err:#}"),
                        _ => "将 QingBox 加入打开方式，并前往 Windows 默认应用设置".to_owned(),
                    };
                    if button_with_hint(
                        ui,
                        defaults,
                        "设为默认应用",
                        Some(Icon::Menu),
                        Style::Outline,
                        &reason,
                    ) {
                        dialog.defaults = Some(crate::explorer::choose_defaults());
                    }
                }
                let cleanup = row(4, "临时文件", "检查所选目录中未完成的轻匣任务", false);
                if button_with_hint(
                    ui,
                    cleanup,
                    "查找临时文件",
                    Some(Icon::Search),
                    Style::Outline,
                    "只查找，确认后才会删除",
                ) {
                    scan = rfd::FileDialog::new()
                        .set_title("选择之前的输出位置，检查中断任务")
                        .pick_folder();
                }
                let y = footer_y + footer * 0.5;
                if button(
                    ui,
                    center(left + 40., y, 90., 36.),
                    "恢复默认",
                    None,
                    Style::Flat,
                ) {
                    *draft = Preferences::default();
                }
                cancel |= button(
                    ui,
                    center(right - 160., y, 88., 36.),
                    "取消",
                    None,
                    Style::Outline,
                );
                apply = button(
                    ui,
                    center(right - 52., y, 104., 36.),
                    "保存设置",
                    None,
                    Style::Primary,
                );
            });
        if apply {
            self.prefs = *draft;
            if self.pack.inputs.is_empty() {
                self.pack.set_format(self.prefs.format);
            }
            self.preview();
            if let Some(path) = &self.theme_file
                && self
                    .prefs
                    .save(&path.with_file_name("settings.ini"))
                    .is_err()
            {
                self.error = Some("本次设置已生效，但未能保存到本机。".into());
            }
        }
        if let Some(parent) = scan {
            self.settings = None;
            self.start("正在查找中断任务", move |progress| {
                Ok(super::Outcome::Scanned(qingbox::Interrupted::scan(
                    &parent, progress,
                )?))
            });
            return;
        }
        if popup.should_close() || apply || cancel {
            self.settings = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_are_bounded_and_contain_no_secret() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("settings.ini");
        Preferences {
            tree: true,
            strict: true,
            format: PackFormat::Seven,
        }
        .save(&f)
        .unwrap();
        let p = Preferences::load(&f);
        assert!(p.strict && p.tree && p.format == PackFormat::Seven);
        fs::write(&f, format!("view=tree\n{}", "x".repeat(513))).unwrap();
        assert!(!Preferences::load(&f).tree);
    }
}
