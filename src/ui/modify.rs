use super::{Desktop, Outcome, art::*, theme::palette, view::dialog_shell};
use eframe::egui::{self, Context, RichText};
use qingbox::ZipPlan;
use std::path::PathBuf;

#[derive(PartialEq)]
enum Change {
    Rename,
    Remove,
    Add,
}
pub(super) struct Edit {
    original: String,
    name: String,
    action: Change,
    inputs: Vec<PathBuf>,
}

impl Edit {
    pub(super) fn for_path(path: String) -> Self {
        Self {
            original: path.clone(),
            name: path,
            action: Change::Rename,
            inputs: Vec::new(),
        }
    }
}

impl Desktop {
    pub(super) fn copy_dialog(&mut self, ctx: &Context) {
        let Some(draft) = &mut self.edit else { return };
        let pal = palette(ctx.style().visuals.dark_mode);
        let mut cancel = false;
        let popup=dialog_shell("edit-copy",pal).show(ctx,|ui|{
            ui.set_width(440.);
            ui.spacing_mut().item_spacing.y=12.;
            ui.label(RichText::new("编辑 ZIP 副本").font(title(18.)));
            ui.add(egui::Label::new(&draft.original).truncate()).on_hover_text(&draft.original);
            ui.horizontal(|ui|{
                ui.selectable_value(&mut draft.action,Change::Rename,"重命名");
                ui.selectable_value(&mut draft.action,Change::Remove,"移除此项");
                ui.selectable_value(&mut draft.action,Change::Add,"添加文件");
            });
            ui.separator();
            let ready=match draft.action{
                Change::Rename=>{
                    ui.label("副本中的完整路径");
                    ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(432.).char_limit(4096));
                    !draft.name.trim().is_empty() && draft.name!=draft.original
                }
                Change::Remove=>{
                    ui.label("新副本将省略此项及其下所有内容。");
                    true
                }
                Change::Add=>{
                    ui.horizontal(|ui|{
                        if ui.button("选择文件…").clicked() && let Some(paths)=rfd::FileDialog::new().pick_files(){draft.inputs=paths;}
                        if ui.button("选择文件夹…").clicked() && let Some(path)=rfd::FileDialog::new().pick_folder(){draft.inputs=vec![path];}
                    });
                    ui.label(format!("将 {} 项添加到副本根目录，同名时停止。",draft.inputs.len()));
                    !draft.inputs.is_empty()
                }
            };
            ui.label(RichText::new("仅支持未加密的普通 ZIP。另存为新文件，保留原包。副本重新压缩，不保留注释和原时间戳。").size(13.).color(pal.muted));
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                let save=ui.add_enabled(ready,egui::Button::new(RichText::new("另存副本…").color(pal.base)).min_size(egui::vec2(114.,34.)).fill(pal.accent)).clicked();
                cancel=ui.add_sized([72.,34.],egui::Button::new("取消")).clicked();
                save
            }).inner
        });
        if popup.inner {
            let mut plan = ZipPlan::default();
            match draft.action {
                Change::Add => plan.add = draft.inputs.clone(),
                Change::Rename => plan
                    .rename
                    .push((draft.original.clone(), draft.name.clone())),
                Change::Remove => plan.remove.push(draft.original.clone()),
            }
            self.save_zip_copy(plan);
        } else if popup.should_close() || cancel {
            self.edit = None;
        }
    }

    pub(super) fn save_zip_copy(&mut self, plan: ZipPlan) {
        let Some(input) = self.archive.source.clone() else {
            return;
        };
        let label = if plan.rebuild {
            "重建目录"
        } else {
            "副本"
        };
        let name = format!(
            "{} - {label}.zip",
            input.file_stem().unwrap_or_default().to_string_lossy()
        );
        let mut dialog = rfd::FileDialog::new()
            .set_title("另存新 ZIP，保留原文件")
            .set_file_name(name)
            .add_filter("ZIP", &["zip"]);
        if let Some(folder) = input.parent() {
            dialog = dialog.set_directory(folder);
        }
        let Some(mut output) = dialog.save_file() else {
            return;
        };
        if !output
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("zip"))
        {
            output.as_mut_os_string().push(".zip");
        }
        self.error = None;
        self.edit = None;
        self.start("正在生成 ZIP 副本", move |progress| {
            let count = qingbox::copy_zip(&input, &output, &plan, progress)?;
            Ok(Outcome::Copied(output, count))
        });
    }
}
