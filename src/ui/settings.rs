use super::{Desktop, art::*, theme::palette, view::dialog_shell};
use eframe::egui::{self, Context, RichText};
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
        let Some(draft) = &mut self.settings else {
            return;
        };
        let pal = palette(ctx.style().visuals.dark_mode);
        let mut apply = false;
        let mut cancel = false;
        let mut scan = None;
        let popup = dialog_shell("settings", pal).show(ctx, |ui| {
            ui.set_width(426.);
            ui.spacing_mut().item_spacing.y = 13.;
            ui.label(RichText::new("偏好设置").font(title(19.)));
            ui.separator();
            egui::Grid::new("options")
                .num_columns(2)
                .spacing([30., 18.])
                .show(ui, |ui| {
                    ui.label("打开压缩包");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut draft.tree, false, "全部路径");
                        ui.selectable_value(&mut draft.tree, true, "按目录浏览");
                    });
                    ui.end_row();
                    ui.label("解压时重名");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut draft.strict, false, "自动编号");
                        ui.selectable_value(&mut draft.strict, true, "停止此包");
                    });
                    ui.end_row();
                    ui.label("默认压缩格式");
                    egui::ComboBox::from_id_salt("default-format")
                        .width(174.)
                        .selected_text(draft.format.label())
                        .show_ui(ui, |ui| {
                            for fmt in PackFormat::ALL {
                                ui.selectable_value(&mut draft.format, fmt, fmt.label());
                            }
                        });
                    ui.end_row();
                });
            ui.label(
                RichText::new("重名规则也适用于批量解压和右键快捷操作。所有模式都保留已有文件。")
                    .color(pal.muted)
                    .size(13.),
            );
            if ui
                .button("查找中断任务的临时文件…")
                .on_hover_text("选择之前的解压位置或压缩包保存目录。查找不会删除文件。")
                .clicked()
            {
                scan = rfd::FileDialog::new()
                    .set_title("选择之前的输出位置，检查中断任务")
                    .pick_folder();
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("恢复默认").clicked() {
                    *draft = Preferences::default();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    apply = ui
                        .add_sized(
                            [84., 32.],
                            egui::Button::new(RichText::new("保存").color(pal.base))
                                .fill(pal.accent),
                        )
                        .clicked();
                    cancel = ui
                        .add_sized([72., 32.], egui::Button::new("取消"))
                        .clicked();
                });
            });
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
