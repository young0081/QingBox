use super::{
    Desktop,
    art::*,
    batch::{BatchPage, State},
    theme::colors,
    view::filename,
};
use eframe::egui::{self, Align2, Rect, ScrollArea, Ui, UiBuilder, pos2, vec2};

enum RowAction {
    Remove(usize),
    Retry(usize),
    Error(String),
    Open(std::path::PathBuf),
}

impl Desktop {
    pub(super) fn batch_table(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter().clone();
        let (l, t, right) = (r.left() + 18., r.top(), r.right() - 16.);
        let pal = colors(ui);
        let count = self.batch.items.len();
        label(
            &p,
            l,
            t + 31.,
            &format!("解压队列  ({count})"),
            title(16.),
            pal.ink,
        );
        if button(
            ui,
            xy(right - 193., t + 14., 130., 34.),
            "添加压缩包",
            Some(Icon::Plus),
            Style::Outline,
        ) {
            self.choose(false);
        }
        if button(
            ui,
            xy(right - 54., t + 14., 54., 34.),
            "清空",
            None,
            Style::Flat,
        ) {
            self.batch = BatchPage::default();
            return;
        }
        p.rect_filled(xy(r.left(), t + 62., r.width(), 33.), 0, pal.raised);
        let state_x = right - 230.;
        label(&p, l, t + 78., "压缩包", font(13.), pal.muted);
        label(&p, state_x, t + 78., "状态", font(13.), pal.muted);
        p.text(
            pos2(right - 11., t + 78.),
            Align2::RIGHT_CENTER,
            "操作",
            font(13.),
            pal.muted,
        );
        let area = xy(r.left() + 3., t + 96., r.width() - 6., r.height() - 104.);
        let mut list = ui.new_child(UiBuilder::new().max_rect(area));
        list.spacing_mut().item_spacing.y = 0.;
        let mut action = None;
        let mut scroll = ScrollArea::vertical()
            .id_salt("queue")
            .auto_shrink([false, false]);
        if let Some(i) = self.batch.active {
            // 让进行中的项目始终位于视口中。
            scroll = scroll.vertical_scroll_offset(((i as f32 + 1.) * 54. - area.height()).max(0.));
        }
        scroll.show_rows(&mut list, 54., count, |ui, range| {
            for index in range {
                let item = &self.batch.items[index];
                let (row, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 54.), egui::Sense::hover());
                let y = row.center().y;
                let p = ui.painter().clone();
                let active = matches!(item.state, State::Active);
                if active || resp.hovered() {
                    p.rect_filled(row, 6, if active { pal.selected } else { pal.hover });
                }
                icon(&p, pos2(l + 10., y), Icon::Archive, pal.accent);
                let w = state_x - l - 50.;
                let source = filename(&item.source);
                let path = if let State::Done(out) = &item.state {
                    out.as_path()
                } else {
                    item.source.parent().unwrap_or(&item.source)
                };
                ui.push_id(index, |ui| {
                    clipped(
                        ui,
                        xy(l + 30., y - 22., w, 23.),
                        &source,
                        font(14.),
                        pal.ink,
                    );
                    clipped(
                        ui,
                        xy(l + 30., y + 1., w, 20.),
                        &path.to_string_lossy(),
                        font(12.),
                        pal.muted,
                    );
                });
                let (state, color) = match &item.state {
                    State::Waiting => ("等待中", pal.muted),
                    State::Active => ("解压中", pal.accent),
                    State::Done(_) => ("已完成", pal.success),
                    State::Failed(_) => ("失败", pal.error),
                    State::Skipped => ("已跳过", pal.muted),
                    State::Locked { retry: false } => ("需要密码", pal.warning),
                    State::Locked { retry: true } => ("密码有误", pal.error),
                };
                p.circle_filled(pos2(state_x + 4., y), 3.5, color);
                label(&p, state_x + 16., y, state, font(13.), color);
                let rect = xy(right - 120., y - 16., 60., 32.);
                let end = xy(right - 60., y - 16., 60., 32.);
                match &item.state {
                    State::Done(out) => {
                        if button(
                            ui,
                            xy(right - 102., y - 16., 102., 32.),
                            "打开目录",
                            Some(Icon::Folder),
                            Style::Flat,
                        ) {
                            action = Some(RowAction::Open(out.clone()));
                        }
                    }
                    State::Active => {
                        ui.place(
                            center(right - 30., y, 22., 22.),
                            egui::Spinner::new().color(pal.accent),
                        );
                    }
                    State::Failed(err) => {
                        if button(
                            ui,
                            xy(right - 150., y - 16., 50., 32.),
                            "详情",
                            None,
                            Style::Flat,
                        ) {
                            action = Some(RowAction::Error(format!(
                                "{}\n{err}",
                                item.source.display()
                            )));
                        }
                        if button(
                            ui,
                            xy(right - 100., y - 16., 50., 32.),
                            "重试",
                            None,
                            Style::Active,
                        ) {
                            action = Some(RowAction::Retry(index));
                        }
                        if button(
                            ui,
                            xy(right - 50., y - 16., 50., 32.),
                            "移除",
                            None,
                            Style::Flat,
                        ) {
                            action = Some(RowAction::Remove(index));
                        }
                    }
                    _ => {
                        if !matches!(item.state, State::Waiting) {
                            let caption = if matches!(item.state, State::Locked { .. }) {
                                "填密码"
                            } else {
                                "重试"
                            };
                            if button(ui, rect, caption, None, Style::Active) {
                                action = Some(RowAction::Retry(index));
                            }
                        }
                        if button(ui, end, "移除", None, Style::Flat) {
                            action = Some(RowAction::Remove(index));
                        }
                    }
                }
            }
        });
        match action {
            Some(RowAction::Remove(i)) => {
                self.batch.items.remove(i);
            }
            Some(RowAction::Retry(i)) => self.batch_one(i, None),
            Some(RowAction::Open(path)) => self.open_directory(&path),
            Some(RowAction::Error(err)) => self.error = Some(err),
            None => (),
        }
    }

    pub(super) fn batch_footer(&mut self, ui: &mut Ui, left: f32, w: f32, h: f32) {
        let pal = colors(ui);
        let p = ui.painter().clone();
        let y = h - 37.;
        let main = xy(w - 172., y - 21., 144., 42.);
        let stats = self.batch.summary();
        let n = self.batch.items.len();
        let complete = stats.done + stats.failed + stats.locked + stats.skipped;
        if n > 0 {
            p.rect_filled(
                xy(left, h - 74., (w - left) * (complete as f32 / n as f32), 3.),
                1,
                pal.accent,
            );
        }
        if let Some(job) = &self.running {
            let cancelling = job.progress.cancelled();
            let phase = if cancelling {
                "正在取消"
            } else {
                "批量解压"
            };
            let done = job.throughput();
            let current = self.batch.active.map_or(0, |i| i + 1);
            clipped(
                ui,
                xy(left + 22., y - 16., w - left - 330., 32.),
                &format!("{phase}    第 {current} / {n} 个    {done}"),
                font(14.),
                pal.ink,
            );
            if button(
                ui,
                xy(w - 294., y - 21., 106., 42.),
                "跳过当前",
                None,
                if cancelling {
                    Style::Disabled
                } else {
                    Style::Flat
                },
            ) {
                self.batch_cancel(false);
            }
            if button(ui, main, "停止队列", None, Style::Outline) {
                self.batch_cancel(true);
            }
            return;
        }
        let mut parts = Vec::new();
        if n == 0 {
            parts.push("等待添加压缩包".to_owned());
        }
        for (count, name) in [
            (stats.waiting, "待处理"),
            (stats.done, "已完成"),
            (stats.failed, "失败"),
            (stats.locked, "需密码"),
            (stats.skipped, "已跳过"),
        ] {
            if count > 0 {
                parts.push(format!("{name} {count}"));
            }
        }
        p.circle_filled(
            pos2(left + 28., y),
            4.,
            if n == 0 {
                pal.muted
            } else if stats.failed > 0 {
                pal.error
            } else {
                pal.accent
            },
        );
        clipped(
            ui,
            xy(left + 42., y - 17., w - left - 230., 34.),
            &parts.join("    "),
            font(14.),
            pal.muted,
        );
        let caption = if n == 0 || stats.waiting == n {
            "开始解压"
        } else if stats.waiting > 0 {
            "继续解压"
        } else if stats.failed + stats.skipped > 0 {
            "重试未完成"
        } else if stats.locked > 0 {
            "输入密码"
        } else {
            "下一批"
        };
        if button(
            ui,
            main,
            caption,
            None,
            if n == 0 {
                Style::Disabled
            } else {
                Style::Primary
            },
        ) {
            self.execute(false);
        }
    }
}
