//! Explicit opt-in to a batch of changes through the visible Windows picker.
use super::{ARCHIVE_EXTENSIONS, art::*, theme::palette, view::dialog_shell};
use crate::explorer::default_apps::Environment;
use eframe::egui::{self, Align2, Context, Sense, Stroke, StrokeKind, pos2, vec2};
use guide::{Next, Task, Update, Worker};
use qingbox_shell::defaults::Confirmation;
use std::sync::mpsc::TryRecvError;

mod guide;
type Extension = &'static str;
const COMMON: &[Extension] = &["zip", "7z", "rar"];

pub(super) struct Dialog {
    assigned: Vec<Extension>,
    selected: Vec<Extension>,
    worker: Option<Worker>,
    focused: bool,
    notice: String,
    error: bool,
    next: Next,
    diagnostic: String,
    copied: bool,
}

impl Dialog {
    pub(super) fn new(ctx: &Context) -> Self {
        let mut dialog = Self {
            assigned: vec![],
            selected: COMMON.to_vec(),
            worker: None,
            focused: true,
            notice: String::new(),
            error: false,
            next: Next::Batch,
            diagnostic: guide::environment_summary(),
            copied: false,
        };
        dialog.start(ctx, Task::Refresh);
        dialog
    }

    fn select(&mut self, items: &[Extension]) {
        self.selected = items
            .iter()
            .copied()
            .filter(|e| !self.assigned.contains(e))
            .collect();
        self.reset_prompt();
    }

    fn reset_prompt(&mut self) {
        self.notice.clear();
        self.error = false;
        self.next = Next::Batch;
        self.copied = false;
    }

    fn start(&mut self, ctx: &Context, task: Task) {
        if !matches!(task, Task::Refresh) {
            self.error = false;
            self.copied = false;
            self.notice = "正在打开 Windows 设置…".into();
        }
        match Worker::start(ctx, task) {
            Ok(worker) => self.worker = Some(worker),
            Err(err) => {
                self.notice = format!("无法启动设置任务，{err}");
                self.error = true;
                self.next = Next::Settings;
                self.diagnostic = format!("{}\nstage=WorkerStart", guide::environment_summary());
            }
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let focused = ctx.input(|i| i.focused);
        if !self.focused && focused && self.worker.is_none() {
            self.start(ctx, Task::Refresh);
        }
        self.focused = focused;
        let Some(worker) = &self.worker else { return };
        match worker.poll() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.notice = "设置任务已中断，请刷新后重试。".into();
                self.error = true;
                self.next = Next::Settings;
                self.diagnostic = format!("{}\nstage=WorkerExit", guide::environment_summary());
            }
            Ok(Update::Waiting(ext, index, total, confirmation)) => {
                let hint = match confirmation {
                    Confirmation::Batch => "请保持系统窗口在前台",
                    Confirmation::InSettings => "请在系统窗口确认轻匣",
                };
                self.notice = format!("正在关联 .{ext}（{index}/{total}），{hint}。按 Esc 停止。");
                ctx.request_repaint();
                return;
            }
            Ok(Update::Finished(current, result)) => {
                if let Some(result) = result {
                    self.error = result.error;
                    self.notice = result.message;
                    self.next = result.next;
                    self.diagnostic = result.diagnostic;
                    self.copied = false;
                } else if current != self.assigned {
                    self.reset_prompt();
                }
                self.assigned = current;
                self.selected.retain(|item| !self.assigned.contains(item));
            }
        }
        self.worker = None;
    }

    pub(super) fn show(&mut self, ctx: &Context) -> bool {
        self.poll(ctx);
        let pal = palette(ctx.style().visuals.dark_mode);
        let size = ctx.content_rect().size();
        let width = (size.x - 56.).clamp(540., 652.);
        let height = (size.y - 72.).clamp(410., 478.);
        let busy = self.worker.is_some();
        let env = Environment::current();
        let guided = env.can_guide();
        let mut back = false;
        let popup = dialog_shell("default-apps", pal)
            .area(
                egui::Modal::default_area(egui::Id::new("default-apps"))
                    .order(egui::Order::Middle)
                    .anchor(Align2::CENTER_CENTER, vec2(0., 8.)),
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
                let bottom = bounds.bottom();
                let style = |s| if busy { Style::Disabled } else { s };
                icon(&p, pos2(left + 10., top + 34.), Icon::Menu, pal.accent);
                label(
                    &p,
                    left + 30.,
                    top + 34.,
                    "设为默认应用",
                    title(20.),
                    pal.ink,
                );
                p.text(
                    pos2(right, top + 34.),
                    Align2::RIGHT_CENTER,
                    format!(
                        "已关联 {} / {}",
                        self.assigned.len(),
                        ARCHIVE_EXTENSIONS.len()
                    ),
                    font(14.),
                    pal.success,
                );
                let info = if env.packaged {
                    "MSIX 版请在 Windows 设置中选择格式，绿色对勾表示已关联。"
                } else if !guided {
                    "当前系统请在 Windows 设置中选择格式，绿色对勾表示已关联。"
                } else {
                    "一键关联会自动替换所选格式的默认应用，也可在系统窗口逐项确认。"
                };
                label(&p, left, top + 66., info, font(13.), pal.muted);
                let controls = top + 106.;
                if guided {
                    for (offset, w, name, list) in [
                        (0., 94., "常用三项", COMMON),
                        (100., 68., "全选", ARCHIVE_EXTENSIONS),
                        (174., 68., "清空", &[]),
                    ] {
                        if button(
                            ui,
                            xy(left + offset, controls - 16., w, 32.),
                            name,
                            None,
                            style(Style::Outline),
                        ) {
                            self.select(list);
                        }
                    }
                }
                if button_with_hint(
                    ui,
                    center(right - 138., controls, 96., 32.),
                    if self.copied {
                        "已复制"
                    } else {
                        "复制诊断"
                    },
                    None,
                    style(Style::Flat),
                    "仅复制版本、系统语言、关联结果和处理阶段。不含文件路径或用户名。",
                ) {
                    ctx.copy_text(self.diagnostic.clone());
                    self.copied = true;
                }
                if button(
                    ui,
                    center(right - 41., controls, 82., 32.),
                    "刷新状态",
                    None,
                    style(Style::Flat),
                ) {
                    self.start(ctx, Task::Refresh);
                }
                const COLS: usize = 7;
                let gap = 8.;
                let rows = ARCHIVE_EXTENSIONS.len().div_ceil(COLS);
                let w = (right - left + gap) / COLS as f32 - gap;
                let grid_top = top + 138.;
                let h = (bottom - 105. - grid_top + gap) / rows as f32 - gap;
                for (index, &ext) in ARCHIVE_EXTENSIONS.iter().enumerate() {
                    let slot = xy(
                        left + (index % COLS) as f32 * (w + gap),
                        grid_top + (index / COLS) as f32 * (h + gap),
                        w,
                        h,
                    );
                    let assigned = self.assigned.contains(&ext);
                    let checked = self.selected.contains(&ext) && guided;
                    let text = ext.to_ascii_uppercase();
                    if assigned {
                        p.rect_filled(slot, 7, pal.success.gamma_multiply(0.12));
                        icon(&p, slot.center() - vec2(20., 0.), Icon::Check, pal.success);
                        p.text(
                            slot.center() + vec2(9., 0.),
                            Align2::CENTER_CENTER,
                            text,
                            font(13.),
                            pal.success,
                        );
                        continue;
                    }
                    if checked {
                        p.rect_filled(slot, 7, pal.selected);
                        p.rect_stroke(slot, 7, Stroke::new(1., pal.accent), StrokeKind::Inside);
                    }
                    let kind = if !guided {
                        Style::Disabled
                    } else if checked {
                        Style::Active
                    } else {
                        Style::Outline
                    };
                    if button(ui, slot, &text, checked.then_some(Icon::Check), style(kind)) {
                        if checked {
                            self.selected.retain(|item| *item != ext);
                        } else {
                            self.selected.push(ext);
                        }
                        self.reset_prompt();
                    }
                }
                let message = if !self.notice.is_empty() {
                    &self.notice
                } else if busy {
                    "正在检查当前默认应用…"
                } else if !guided {
                    "在系统设置中搜索 QingBox，返回后自动刷新。"
                } else if self.assigned.len() == ARCHIVE_EXTENSIONS.len() {
                    "所有支持的格式均已由轻匣打开。"
                } else if self.selected.is_empty() {
                    "绿色对勾表示已关联。请选择要更改的格式。"
                } else if self.selected.contains(&"iso") || self.selected.contains(&"jar") {
                    "包含系统镜像或 Java 程序，双击将用轻匣打开。按 Esc 可停止。"
                } else {
                    "绿色对勾表示已关联。操作时请勿切换窗口，按 Esc 可停止。"
                };
                clipped(
                    ui,
                    xy(left, bottom - 96., right - left, 28.),
                    message,
                    font(13.),
                    if self.error { pal.error } else { pal.muted },
                );
                p.hline(left..=right, bottom - 65., Stroke::new(1., pal.line));
                let y = bottom - 33.;
                let next = if guided { self.next } else { Next::Settings };
                let ready = !busy && !self.selected.is_empty();
                if guided {
                    if button(
                        ui,
                        center(left + 44., y, 88., 36.),
                        "系统设置",
                        None,
                        style(if next == Next::Settings {
                            Style::Primary
                        } else {
                            Style::Flat
                        }),
                    ) {
                        self.start(ctx, Task::Settings);
                    }
                    if button_with_hint(
                        ui,
                        center(left + 147., y, 104., 36.),
                        "逐项确认",
                        None,
                        if !ready {
                            Style::Disabled
                        } else if next == Next::Confirm {
                            Style::Primary
                        } else {
                            Style::Outline
                        },
                        "自动找到每种格式并选中轻匣，由你在 Windows 中确认。关闭选择框可停止。",
                    ) {
                        self.start(
                            ctx,
                            Task::Associate(self.selected.clone(), Confirmation::InSettings),
                        );
                    }
                }
                back = button(
                    ui,
                    center(right - 197., y, 88., 36.),
                    if busy { "停止并返回" } else { "返回" },
                    None,
                    Style::Outline,
                );
                let primary = if !guided {
                    "打开系统设置".into()
                } else if self.assigned.len() == ARCHIVE_EXTENSIONS.len() {
                    "已全部关联".into()
                } else {
                    format!("一键关联 ({})", self.selected.len())
                };
                if button(
                    ui,
                    center(right - 70., y, 140., 36.),
                    &primary,
                    None,
                    if busy || (guided && !ready) {
                        Style::Disabled
                    } else if guided && next != Next::Batch {
                        Style::Outline
                    } else {
                        Style::Primary
                    },
                ) {
                    self.start(
                        ctx,
                        if guided {
                            Task::Associate(self.selected.clone(), Confirmation::Batch)
                        } else {
                            Task::Settings
                        },
                    );
                }
            });
        back || popup.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_skip_existing_handlers_and_leave_special_formats_opt_in() {
        let mut dialog = Dialog {
            assigned: vec!["7z", "cbz"],
            selected: vec![],
            worker: None,
            focused: true,
            notice: String::new(),
            error: false,
            next: Next::Batch,
            diagnostic: String::new(),
            copied: false,
        };
        dialog.select(COMMON);
        assert_eq!(dialog.selected, ["zip", "rar"]);
        dialog.select(ARCHIVE_EXTENSIONS);
        assert!(dialog.selected.contains(&"iso") && dialog.selected.contains(&"jar"));
        assert_eq!(dialog.selected.len(), ARCHIVE_EXTENSIONS.len() - 2);
        assert!(dialog.assigned.iter().all(|e| !dialog.selected.contains(e)));
        dialog.select(&[]);
        assert!(dialog.selected.is_empty());
        assert_eq!(dialog.assigned, ["7z", "cbz"]);
    }
}
