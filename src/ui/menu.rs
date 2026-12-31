use super::{art::*, theme::palette, view::dialog_shell};
use crate::explorer::{self, Action, Feature, Status};
use eframe::egui::{Align2, Context, RichText, ScrollArea, Sense, Stroke, vec2};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

fn installed() -> bool {
    std::env::current_exe().is_ok_and(|exe| explorer::has_menu_component(&exe))
}

pub(super) struct Dialog {
    feature: Feature,
    defaults: Option<super::defaults::Dialog>,
    pending: Option<Receiver<anyhow::Result<Status>>>,
    result: Option<anyhow::Result<Status>>,
}

impl Dialog {
    pub(super) fn new(ctx: &Context) -> Self {
        let mut dialog = Self {
            feature: if installed() {
                Feature::Modern
            } else {
                Feature::Menu
            },
            pending: None,
            defaults: None,
            result: None,
        };
        if !qingbox_shell::is_packaged() {
            dialog.start(ctx, Action::Inspect);
        }
        dialog
    }

    fn start(&mut self, ctx: &Context, action: Action) {
        let feature = self.feature;
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        self.result = None;
        match thread::Builder::new()
            .name("explorer-menu".into())
            .spawn(move || {
                let _ = tx.send(explorer::run(action, feature));
                repaint.request_repaint();
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(e) => self.result = Some(Err(e.into())),
        }
    }

    fn poll(&mut self) {
        if let Some(pending) = &self.pending {
            self.result = Some(match pending.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("读取菜单状态时发生错误")),
            });
            self.pending = None;
        }
    }

    pub(super) fn show(&mut self, ctx: &Context) -> bool {
        if let Some(defaults) = &mut self.defaults {
            if defaults.show(ctx) {
                self.defaults = None;
                self.start(ctx, Action::Inspect);
            }
            return false;
        }
        self.poll();
        let pal = palette(ctx.style().visuals.dark_mode);
        if qingbox_shell::is_packaged() {
            let result=dialog_shell("packaged-menu",pal).show(ctx,|ui|{
                ui.set_width(402.);
                ui.spacing_mut().item_spacing.y=14.;
                ui.label(RichText::new("资源管理器集成").font(title(18.)));
                ui.label("此版本通过 Windows 安装包提供右键菜单和打开方式。可在系统设置中更改默认应用，卸载时由 Windows 移除相关入口。");
                ui.button("关闭").clicked()
            });
            return result.inner || result.should_close();
        }
        let mut action = None;
        let popup = dialog_shell("explorer-menu", pal).show(ctx, |ui| {
            const WIDTH: f32 = 512.;
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 12.;
            let associations = self.feature == Feature::OpenWith;
            let modern = self.feature == Feature::Modern;
            let needs_setup = modern && !installed();
            let (state, color, primary, operation) = match &self.result {
                _ if needs_setup => ("需要安装版", pal.warning, "未安装组件", None),
                None => ("处理中", pal.muted, "请稍候", None),
                Some(Ok(Status::Enabled)) => ("已启用", pal.success, "移除", Some(Action::Remove)),
                Some(Ok(Status::Disabled)) => (
                    "未启用",
                    pal.muted,
                    if modern {
                        "启用一级菜单"
                    } else {
                        "启用"
                    },
                    Some(Action::Enable),
                ),
                Some(Ok(Status::Outdated)) => {
                    ("需要更新", pal.warning, "更新", Some(Action::Enable))
                }
                Some(Err(_)) => ("不可用", pal.error, "重新检查", Some(Action::Inspect)),
            };
            let (head, _) = ui.allocate_exact_size(vec2(WIDTH, 26.), Sense::hover());
            label(
                ui.painter(),
                head.left(),
                head.center().y,
                "资源管理器",
                title(18.),
                pal.ink,
            );
            ui.painter().text(
                head.right_center(),
                Align2::RIGHT_CENTER,
                state,
                font(13.),
                color,
            );
            let (tabs, _) = ui.allocate_exact_size(vec2(WIDTH, 38.), Sense::hover());
            ui.painter().rect_filled(tabs, 9, pal.base);
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                for (i, (feature, name)) in [
                    (Feature::Modern, "Win11 一级菜单"),
                    (Feature::Menu, "经典菜单"),
                    (Feature::OpenWith, "打开方式"),
                ]
                .into_iter()
                .enumerate()
                {
                    let w = (WIDTH - 6.) / 3.;
                    let tab = xy(tabs.left() + 3. + w * i as f32, tabs.top() + 3., w, 32.);
                    let selected = self.feature == feature;
                    if selected {
                        ui.painter().rect_filled(tab, 6, pal.selected);
                    }
                    if button(
                        ui,
                        tab,
                        name,
                        None,
                        if selected { Style::Active } else { Style::Flat },
                    ) && !selected
                    {
                        self.feature = feature;
                        action = Some(Action::Inspect);
                    }
                }
            });
            if associations {
                ui.label(
                    RichText::new("启用后，可在文件的「打开方式」中选择轻匣。").font(font(15.)),
                );
                ui.label(
                    RichText::new("查看当前默认应用，在支持的 Windows 11 系统上可批量关联。")
                        .font(font(13.))
                        .color(pal.muted),
                );
                let (open, _) = ui.allocate_exact_size(vec2(168., 36.), Sense::hover());
                let style = if self.pending.is_some() {
                    Style::Disabled
                } else {
                    Style::Outline
                };
                if button(ui, open, "设为默认应用", Some(Icon::Menu), style) {
                    self.defaults = Some(super::defaults::Dialog::new(ctx));
                }
            } else {
                let (preview, _) = ui.allocate_exact_size(vec2(WIDTH, 192.), Sense::hover());
                let p = ui.painter();
                p.rect_filled(preview, 8, pal.base);
                use qingbox_shell::Intent;
                for (n, (intent, glyph, desc)) in [
                    (Intent::Open, Icon::Archive, "查看内容或加入队列"),
                    (Intent::Folder, Icon::Folder, "直接解压，独立目录"),
                    (Intent::Here, Icon::Down, "直接解压，保留已有项"),
                    (Intent::ZipFolder, Icon::Up, "单个文件夹，一键生成 ZIP"),
                    (Intent::Seven, Icon::Up, "单个文件或文件夹，7Z 标准档"),
                    (Intent::Create, Icon::Stack, "自选格式、加密或分卷"),
                ]
                .into_iter()
                .enumerate()
                {
                    let y = preview.top() + 16. + 32. * n as f32;
                    if n > 0 {
                        p.hline(
                            preview.left() + 14. ..=preview.right() - 14.,
                            y - 16.,
                            Stroke::new(1., pal.line),
                        );
                    }
                    icon(
                        p,
                        eframe::egui::pos2(preview.left() + 22., y),
                        glyph,
                        pal.accent,
                    );
                    let text = if modern {
                        intent.title_for(std::path::Path::new(if intent == Intent::Folder {
                            "照片.zip"
                        } else {
                            "照片"
                        }))
                    } else {
                        intent.title().to_owned()
                    };
                    label(p, preview.left() + 42., y, &text, font(14.), pal.ink);
                    p.text(
                        eframe::egui::pos2(preview.right() - 14., y),
                        Align2::RIGHT_CENTER,
                        desc,
                        font(13.),
                        pal.muted,
                    );
                }
                let description = if needs_setup {
                    "请运行 QingBox-Setup.exe 安装一级菜单组件。便携版支持经典菜单。"
                } else if modern {
                    "直接右键文件或文件夹即可看到轻匣。文件夹只显示压缩命令。"
                } else {
                    "Windows 11 需按 Shift+F10 或选「显示更多选项」。一级菜单需单独启用。"
                };
                ui.label(RichText::new(description).font(font(13.)).color(pal.muted));
            }
            let outdated = matches!(self.result, Some(Ok(Status::Outdated)));
            if let Some(Err(err)) = &self.result
                && !needs_setup
            {
                ScrollArea::vertical().max_height(48.).show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("{err:#}"))
                            .font(font(13.))
                            .color(pal.error),
                    );
                });
            } else {
                let hint = if modern {
                    if matches!(self.result, Some(Ok(Status::Enabled))) {
                        "已核实 Windows 注册。若尚未出现，请重新打开资源管理器窗口。"
                    } else if needs_setup {
                        "安装后，请在安装目录中打开轻匣管理一级菜单。"
                    } else {
                        "本地开发包可能需要 Windows 管理员确认。保留默认打开方式。"
                    }
                } else if outdated {
                    "程序位置已变或设置不完整。更新后将使用当前的轻匣。"
                } else {
                    "仅对当前用户生效，保留默认打开方式。删除轻匣前请先移除。"
                };
                ui.label(RichText::new(hint).font(font(13.)).color(if outdated {
                    pal.warning
                } else {
                    pal.muted
                }));
            }
            let (row, _) = ui.allocate_exact_size(vec2(WIDTH, 38.), Sense::hover());
            let at = |dx, w| xy(row.left() + dx, row.top(), w, row.height());
            if outdated && button(ui, at(0., 86.), "移除", None, Style::Flat) {
                action = Some(Action::Remove);
            }
            let close_style = if self.pending.is_some() {
                Style::Disabled
            } else {
                Style::Outline
            };
            let close = button(ui, at(WIDTH - 212., 88.), "关闭", None, close_style);
            let style = if operation.is_none() {
                Style::Disabled
            } else {
                Style::Primary
            };
            if button(ui, at(WIDTH - 114., 114.), primary, None, style) {
                action = operation;
            }
            close
        });
        if let Some(action) = action {
            self.start(ctx, action);
            return false;
        }
        self.pending.is_none() && (popup.inner || popup.should_close())
    }
}
