//! Explorer's direct actions own only this small window. They never render or
//! dispatch input to the archive browser, even on the first or last frame.
use super::{
    Desktop, Mode, PackFormat, PasswordDialog, PasswordUse, Running,
    art::*,
    batch::State,
    theme::{colors, palette},
    view::filename,
};
use eframe::egui::{
    Align2, CentralPanel, Context, Frame, Key, RichText, ScrollArea, Sense, TextEdit, Ui,
    UiBuilder, ViewportCommand, pos2,
};
use std::{ffi::OsString, time::Duration};

pub(crate) const SIZE: [f32; 2] = [432., 176.];

pub(crate) fn handles(arg: Option<&OsString>) -> bool {
    pack_format(arg).is_some()
        || arg.is_some_and(|s| s == "--extract-folder" || s == "--extract-here")
}

pub(super) fn pack_format(arg: Option<&OsString>) -> Option<PackFormat> {
    match arg?.to_str()? {
        "--zip-folder" => Some(PackFormat::Zip),
        "--7z-here" => Some(PackFormat::Seven),
        _ => None,
    }
}

impl Desktop {
    pub(super) fn quick_frame(&mut self, ctx: &Context) {
        if ctx.input(|i| i.key_pressed(Key::Escape) || i.viewport().close_requested()) {
            self.request_close();
        }
        self.poll(ctx);
        if self.running.is_none() {
            if self.closing {
                return;
            }
            if self.mode == Mode::Batch && self.error.is_none() && self.password_dialog.is_none() {
                self.quick_batch_result();
            }
            if self.password_dialog.is_none() && self.error.is_none() {
                self.request_close();
                return;
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(40));
        }

        let pal = palette(ctx.style().visuals.dark_mode);
        CentralPanel::default()
            .frame(Frame::NONE.fill(pal.base))
            .show(ctx, |ui| {
                let w = ui.max_rect().width();
                let drag = ui.interact(xy(0., 0., w, 45.), ui.id().with("drag"), Sense::drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                let p = ui.painter();
                draw_image(p, &self.art.logo, xy(19., 15., 21., 21.));
                let heading = if self.error.is_some() {
                    "任务未完成"
                } else if self.password_dialog.is_some() {
                    "输入压缩包密码"
                } else if self.closing {
                    "正在取消"
                } else if self.mode == Mode::Pack {
                    self.running.as_ref().map_or("正在压缩", |job| job.label)
                } else {
                    "正在解压"
                };
                label(p, 49., 25., heading, title(16.), pal.ink);
                if let Some(message) = &self.error {
                    let mut area =
                        ui.new_child(UiBuilder::new().max_rect(xy(21., 43., w - 42., 77.)));
                    ScrollArea::vertical()
                        .max_height(77.)
                        .show(&mut area, |ui| {
                            ui.label(RichText::new(message).font(font(13.)).color(pal.error));
                        });
                    if button(
                        ui,
                        xy(w - 98., 126., 78., 32.),
                        "关闭",
                        None,
                        Style::Outline,
                    ) || ctx.input(|i| i.key_pressed(Key::Enter))
                    {
                        self.request_close();
                    }
                    return;
                }
                let index =
                    self.batch
                        .active
                        .or_else(|| match self.password_dialog.as_ref()?.purpose {
                            PasswordUse::Batch(i) => Some(i),
                            _ => None,
                        });
                let source = match self.mode {
                    Mode::Pack => self.pack.inputs.first(),
                    Mode::Extract => self.archive.source.as_ref(),
                    Mode::Batch => index
                        .and_then(|i| self.batch.items.get(i))
                        .map(|item| &item.source),
                };
                if let Some(path) = source {
                    let name = if let Some(i) = index {
                        format!(
                            "{} / {}    {}",
                            i + 1,
                            self.batch.items.len(),
                            filename(path)
                        )
                    } else {
                        filename(path)
                    };
                    clipped(ui, xy(21., 48., w - 42., 24.), &name, font(14.), pal.ink);
                }
                if self.password_dialog.is_some() {
                    self.quick_password(ui, w);
                } else if let Some(job) = &self.running {
                    progress(ui, w, job);
                    if button(
                        ui,
                        xy(w - 98., 126., 78., 32.),
                        "取消",
                        None,
                        if self.closing {
                            Style::Disabled
                        } else {
                            Style::Outline
                        },
                    ) {
                        self.request_close();
                    }
                }
            });
    }

    // Finish the unlocked items first. A retry only processes the affected archive.
    fn quick_batch_result(&mut self) {
        let mut failures = Vec::new();
        for (index, item) in self.batch.items.iter().enumerate() {
            match &item.state {
                State::Locked { retry } => {
                    self.password_dialog =
                        Some(PasswordDialog::new(PasswordUse::Batch(index), *retry));
                    return;
                }
                State::Failed(reason) => {
                    failures.push(format!("{}　{reason}", filename(&item.source)))
                }
                _ => (),
            }
        }
        if !failures.is_empty() {
            self.error = Some(failures.join("\n"));
        }
    }

    fn quick_password(&mut self, ui: &mut Ui, w: f32) {
        let Some(dialog) = &mut self.password_dialog else {
            return;
        };
        let pal = colors(ui);
        let mut field = ui.new_child(UiBuilder::new().max_rect(xy(21., 79., w - 42., 36.)));
        let mut edit = TextEdit::singleline(&mut *dialog.draft)
            .id_salt("quick-password")
            .password(true)
            .font(font(15.))
            .margin(7.)
            .desired_width(w - 56.)
            .hint_text("密码")
            .show(&mut field);
        edit.state.clear_undoer();
        edit.state.store(ui.ctx(), edit.response.id);
        if !dialog.focused {
            edit.response.request_focus();
            dialog.focused = true;
        }
        if dialog.retry {
            label(
                ui.painter(),
                21.,
                142.,
                "密码有误或文件已损坏",
                font(13.),
                pal.error,
            );
        }
        let ready = !dialog.draft.is_empty();
        if button(
            ui,
            xy(w - 185., 126., 78., 32.),
            "取消",
            None,
            Style::Outline,
        ) {
            self.request_close();
        } else if (button(
            ui,
            xy(w - 98., 126., 78., 32.),
            "继续",
            None,
            if ready {
                Style::Primary
            } else {
                Style::Disabled
            },
        ) || ui.input(|i| i.key_pressed(Key::Enter)))
            && ready
        {
            self.submit_password();
        }
    }
}

fn progress(ui: &Ui, w: f32, job: &Running) {
    let pal = colors(ui);
    let p = ui.painter();
    let track = xy(21., 88., w - 42., 7.);
    p.rect_filled(track, 4, pal.line);
    if let Some(total) = job.progress.total_bytes().or(job.total).filter(|n| *n > 0) {
        let fraction = (job.progress.bytes() as f64 / total as f64).min(1.);
        p.text(
            pos2(w - 21., 25.),
            Align2::RIGHT_CENTER,
            format!("{}%", (fraction * 100.) as u32),
            title(16.),
            pal.accent,
        );
        if fraction > 0. {
            p.rect_filled(
                track.with_max_x(track.left() + track.width() * fraction as f32),
                4,
                pal.accent,
            );
        }
    } else {
        // Streams without a declared size have no reliable percentage.
        let phase = (job.started.elapsed().as_secs_f32() * 3.).cos();
        let x = track.left() + track.width() * 0.37 * (1. - phase);
        p.rect_filled(
            xy(x, track.top(), track.width() * 0.26, track.height()),
            4,
            pal.accent,
        );
    }
    clipped(
        ui,
        xy(21., 126., w - 132., 32.),
        &job.throughput(),
        font(13.),
        pal.muted,
    );
}
