use crate::{
    art::*,
    engine::{self, Options, Scope, Summary, VERSION},
    theme::{self, colors},
};
use anyhow::{Context as _, Result};
use eframe::egui::{
    self, Align2, CentralPanel, Color32, Context, CursorIcon, Frame, Key, PointerButton, RichText,
    Sense, Stroke, StrokeKind, Ui, ViewportCommand, pos2, vec2,
};
use std::{
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

const W: f32 = 582.;
const H: f32 = 420.;
const LEFT: f32 = 32.;
const RIGHT: f32 = W - LEFT;
const WIDTH: f32 = RIGHT - LEFT;

pub fn launch(payload: Option<&'static [u8]>) {
    if let Err(e) = open(payload) {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("轻匣 QingBox")
            .set_description(format!("{e:#}"))
            .show();
    }
}
fn open(payload: Option<&'static [u8]>) -> Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_inner_size([W, H])
        .with_drag_and_drop(false);
    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/qingbox.png"))
    {
        viewport = viewport.with_icon(icon);
    }
    let name = if payload.is_some() {
        "安装轻匣  ·  QingBox"
    } else {
        "卸载轻匣  ·  QingBox"
    };
    eframe::run_native(
        name,
        eframe::NativeOptions {
            viewport,
            centered: true,
            ..Default::default()
        },
        Box::new(move |cc| {
            qingbox_windows::round_dialog(cc);
            let images = init(&cc.egui_ctx, false)?;
            if let Some(path) = theme::preference_path() {
                cc.egui_ctx.set_theme(theme::load(&path));
            }
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            let scope = Scope::user()?;
            let path = scope.installed()?;
            let previous = if payload.is_some() {
                scope.update_from()?
            } else {
                None
            };
            let page = match (payload.is_some(), path.is_some()) {
                (true, true) => Page::Present,
                (false, false) => Page::Absent,
                _ => Page::Ready,
            };
            let dir = path.unwrap_or(engine::default_dir()?);
            let modern = winreg::HKLM
                .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
                .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .is_some_and(|build| build >= 22000);
            Ok(Box::new(Wizard {
                payload,
                previous,
                images,
                page,
                progress: (0., "正在准备"),
                rx: None,
                win11: modern,
                allow_fallback: true,
                options: Options {
                    dir,
                    fallback: None,
                    modern,
                    classic: true,
                    desktop: false,
                },
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
enum Page {
    Ready,
    Present,
    Absent,
    Running,
    Done(Summary),
    Error(String),
}
enum Message {
    Progress(f32, &'static str),
    Finished(Result<Summary>),
}
struct Wizard {
    payload: Option<&'static [u8]>,
    previous: Option<String>,
    images: Images,
    options: Options,
    allow_fallback: bool,
    win11: bool,
    page: Page,
    rx: Option<Receiver<Message>>,
    progress: (f32, &'static str),
}
impl Wizard {
    fn start(&mut self, ctx: &Context) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let mut options = self.options.clone();
        if self.allow_fallback && self.payload.is_some() && self.previous.is_none() {
            options.fallback = engine::user_fallback(&options.dir).ok();
        }
        let payload = self.payload;
        let previous = self.previous.clone();
        self.page = Page::Running;
        self.progress = (0., "正在准备");
        match thread::Builder::new()
            .name("QingBox-Setup".into())
            .spawn(move || {
                let notify = |value, text| {
                    let _ = tx.send(Message::Progress(value, text));
                    ctx.request_repaint();
                };
                let result = (|| {
                    let scope = Scope::user()?;
                    match (payload, previous.as_deref()) {
                        (Some(bytes), Some(from)) => engine::update(
                            &scope,
                            &options.dir,
                            from,
                            bytes,
                            env!("QINGBOX_PAYLOAD_SHA256"),
                            &notify,
                        ),
                        (Some(bytes), None) => engine::install(
                            &scope,
                            &options,
                            bytes,
                            env!("QINGBOX_PAYLOAD_SHA256"),
                            &notify,
                        ),
                        (None, _) => engine::uninstall(&scope, &options.dir, &notify),
                    }
                })();
                let _ = tx.send(Message::Finished(result));
                ctx.request_repaint();
            }) {
            Ok(_) => self.rx = Some(rx),
            Err(e) => self.page = Page::Error(e.to_string()),
        }
    }
    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        loop {
            match rx.try_recv() {
                Ok(Message::Progress(v, s)) => self.progress = (v, s),
                Ok(Message::Finished(result)) => {
                    self.page = match result {
                        Ok(s) => {
                            if let Some(dir) = &s.relocated {
                                self.options.dir = dir.clone();
                            }
                            Page::Done(s)
                        }
                        Err(e) => Page::Error(format!("{e:#}")),
                    };
                    self.rx = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.page = Page::Error("操作中断，请重新检查安装状态。".into());
                    self.rx = None;
                    return;
                }
            }
        }
    }
    fn caption(&self, ui: &mut Ui) {
        let ctx = ui.ctx();
        let p = ui.painter();
        let pal = colors(ui);
        draw_image(p, &self.images.logo, xy(17., 11., 18., 18.));
        label(p, 43., 20., "轻匣   QingBox", font(13.), pal.muted);
        let drag = ui.interact(
            xy(0., 0., W - 88., 40.),
            ui.id().with("drag"),
            Sense::click_and_drag(),
        );
        if drag.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        for close in [false, true] {
            let area = xy(W - if close { 44. } else { 88. }, 0., 44., 38.);
            let response = ui
                .interact(area, ui.id().with(("caption", close)), Sense::click())
                .on_hover_text(if close { "关闭" } else { "最小化" });
            let on = response.hovered() || response.has_focus();
            let enabled = !(close && self.rx.is_some());
            if on && enabled {
                p.rect_filled(
                    area,
                    0,
                    if close {
                        theme::rgb(0xC33245)
                    } else {
                        pal.hover
                    },
                );
            }
            let pen = Stroke::new(
                1.2,
                if on && close {
                    Color32::WHITE
                } else if !enabled {
                    pal.border
                } else {
                    pal.muted
                },
            );
            let c = area.center();
            if close {
                for x in [-4.5, 4.5] {
                    let d = vec2(x, 4.5);
                    p.line_segment([c - d, c + d], pen);
                }
            } else {
                p.hline(c.x - 5. ..=c.x + 5., c.y, pen);
            }
            if enabled && response.clicked() {
                ctx.send_viewport_cmd(if close {
                    ViewportCommand::Close
                } else {
                    ViewportCommand::Minimized(true)
                });
            }
        }
    }
    fn heading(&self, ui: &Ui) {
        let installing = self.payload.is_some();
        let updating = self.previous.is_some();
        let (heading, sub) = match &self.page {
            Page::Present
                if self
                    .previous
                    .as_deref()
                    .is_some_and(|v| v.starts_with("1.1."))
                    && VERSION.starts_with("1.0.") =>
            {
                ("更新轻匣", "本次更正版本号，保留现有功能。请先关闭轻匣。")
            }
            Page::Present if updating => {
                ("更新轻匣", "将更新到原安装位置，请先关闭正在运行的轻匣。")
            }
            Page::Present => ("轻匣已安装", "可直接启动轻匣，或打开独立卸载程序。"),
            Page::Absent => ("未检测到安装版", "当前用户没有已登记的轻匣安装记录。"),
            Page::Ready if installing => ("安装轻匣", ""),
            Page::Ready => ("卸载轻匣", "请先关闭正在运行的轻匣，再确认卸载。"),
            Page::Running if updating => ("正在更新", "正在校验并替换程序文件，请稍候。"),
            Page::Running if installing => ("正在安装", "正在为当前用户配置轻匣。"),
            Page::Running => ("正在卸载", "请等到清理完成后再关闭窗口。"),
            Page::Done(_) if updating => ("更新完成", "已保留你的个人设置、快捷方式和其他文件。"),
            Page::Done(_) if installing => {
                ("安装完成", "现在可以打开压缩包，或从开始菜单启动轻匣。")
            }
            Page::Done(_) => ("卸载完成", "你的压缩包、解压结果与个人设置均已保留。"),
            Page::Error(_) if updating => ("更新遇到问题", "检查下方提示后可以返回重试。"),
            Page::Error(_) if installing => ("安装遇到问题", "检查下方提示后可以返回重试。"),
            Page::Error(_) => ("卸载遇到问题", "检查下方提示后可以返回重试。"),
        };
        let pal = colors(ui);
        let p = ui.painter();
        label(p, LEFT, 81., heading, title(27.), pal.ink);
        let details = format!("版本 {VERSION}    ·    Windows x64    ·    仅当前用户");
        label(
            p,
            LEFT,
            118.,
            if sub.is_empty() { &details } else { sub },
            font(13.5),
            pal.muted,
        );
        draw_image(p, &self.images.cover, xy(RIGHT - 116., 32., 117., 117.));
        p.hline(LEFT..=RIGHT, 151., Stroke::new(1., pal.line));
    }
    fn path(&self, ui: &mut Ui, edit: bool) {
        let pal = colors(ui);
        label(ui.painter(), LEFT, 175., "安装位置", title(14.), pal.ink);
        let area = xy(LEFT, 193., WIDTH - if edit { 91. } else { 0. }, 36.);
        let p = ui.painter();
        p.rect_filled(area, 6, pal.rail);
        p.rect_stroke(area, 6, Stroke::new(1., pal.line), StrokeKind::Inside);
        icon(p, pos2(LEFT + 19., 211.), Icon::Folder, pal.muted);
        let display = self.options.dir.display().to_string();
        clipped(
            ui,
            area.shrink2(vec2(10., 0.)).with_min_x(LEFT + 38.),
            &display,
            font(13.),
            pal.ink,
        );
    }
    fn form(&mut self, ui: &mut Ui) {
        let installing = self.payload.is_some();
        let edit = matches!(self.page, Page::Ready) && installing;
        self.path(ui, edit);
        let pal = colors(ui);
        if edit {
            if button(
                ui,
                xy(RIGHT - 81., 193., 81., 36.),
                "更改…",
                None,
                Style::Outline,
            ) && let Some(parent) = rfd::FileDialog::new()
                .set_title("选择安装位置，文件将放入 QingBox 目录")
                .pick_folder()
            {
                self.options.dir = if parent.file_name().is_some_and(|n| n == "QingBox") {
                    parent
                } else {
                    parent.join("QingBox")
                };
            }
            let mut y = 257.;
            if self.win11 {
                check(
                    ui,
                    y,
                    "Windows 11 一级右键菜单",
                    "可能需要管理员确认",
                    &mut self.options.modern,
                );
                y += 34.;
            }
            check(
                ui,
                y,
                "经典右键菜单",
                "显示更多选项  ·  Shift+F10",
                &mut self.options.classic,
            );
            check(
                ui,
                y + 34.,
                "创建桌面快捷方式",
                "",
                &mut self.options.desktop,
            );
        } else if let Some(previous) = &self.previous {
            row(
                ui,
                260.,
                "版本更新",
                &format!("v{previous}    →    v{VERSION}"),
                pal.accent,
            );
            row(
                ui,
                294.,
                "保留",
                "个人设置、快捷方式和原有菜单选择",
                pal.ink,
            );
            row(
                ui,
                326.,
                "系统集成",
                "更新一级菜单时可能需要管理员确认",
                pal.muted,
            );
        } else if installing {
            label(
                ui.painter(),
                LEFT,
                268.,
                "如需管理右键菜单，请打开轻匣左下方的「右键菜单」。",
                font(14.),
                pal.ink,
            );
            label(
                ui.painter(),
                LEFT,
                305.,
                "更换安装位置前，请先卸载当前版本。",
                font(14.),
                pal.muted,
            );
        } else {
            row(
                ui,
                267.,
                "将移除",
                "程序文件、已登记的快捷方式和菜单",
                pal.ink,
            );
            row(
                ui,
                308.,
                "将保留",
                "压缩包、解压结果、个人设置和自行添加的文件",
                pal.success,
            );
        }
    }
    fn content(&mut self, ui: &mut Ui) {
        let pal = colors(ui);
        match &self.page {
            Page::Ready | Page::Present => self.form(ui),
            Page::Absent => {
                label(
                    ui.painter(),
                    LEFT,
                    204.,
                    "如果你使用的是便携版",
                    title(16.),
                    pal.ink,
                );
                text_block(
                    ui,
                    233.,
                    100.,
                    "先在轻匣中移除已启用的经典菜单和打开方式，再删除便携程序。此卸载器不会搜索或删除便携版文件。",
                    pal.muted,
                );
            }
            Page::Running => {
                label(
                    ui.painter(),
                    LEFT,
                    224.,
                    self.progress.1,
                    title(15.),
                    pal.ink,
                );
                let bar = xy(LEFT, 253., WIDTH, 6.);
                ui.painter().rect_filled(bar, 3, pal.line);
                ui.painter().rect_filled(
                    bar.with_max_x(LEFT + WIDTH * self.progress.0),
                    3,
                    pal.accent,
                );
                clipped(
                    ui,
                    xy(LEFT, 274., WIDTH, 30.),
                    &self.options.dir.display().to_string(),
                    font(13.),
                    pal.muted,
                );
            }
            Page::Done(s) => {
                let y = if self.payload.is_some() {
                    let state = |ok, selected| {
                        if ok {
                            "已注册"
                        } else if self.previous.is_some() || selected {
                            "未启用"
                        } else {
                            "未选择"
                        }
                    };
                    row(
                        ui,
                        185.,
                        "一级菜单",
                        state(s.modern, self.options.modern),
                        if s.modern { pal.success } else { pal.muted },
                    );
                    row(
                        ui,
                        221.,
                        "经典菜单",
                        state(s.classic, self.options.classic),
                        if s.classic { pal.success } else { pal.muted },
                    );
                    247.
                } else {
                    185.
                };
                if s.notes.is_empty() {
                    let message = if s.modern {
                        "右键文件夹可用轻匣压缩。右键压缩包可选择打开或解压。若菜单尚未刷新，请重新打开资源管理器窗口。"
                    } else if s.classic {
                        "在 Windows 11 中选择「显示更多选项」或按 Shift+F10 使用经典菜单。"
                    } else if self.payload.is_none() {
                        "关闭此窗口后，卸载程序会完成最后的清理。"
                    } else {
                        "如需启用菜单，请在轻匣左下角选择「右键菜单」。"
                    };
                    text_block(ui, y, 342. - y, message, pal.muted);
                } else {
                    text_block(ui, y, 342. - y, &s.notes.join("\n"), pal.warning);
                }
            }
            Page::Error(err) => text_block(ui, 179., 155., err, pal.error),
        }
    }
    fn execute(&mut self, ui: &Ui, name: &str) {
        let result = Command::new(self.options.dir.join(name))
            .current_dir(&self.options.dir)
            .spawn()
            .context("无法启动程序");
        match result {
            Ok(_) => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
            Err(e) => self.page = Page::Error(format!("{e:#}")),
        }
    }
    fn footer(&mut self, ui: &mut Ui) {
        let pal = colors(ui);
        ui.painter()
            .rect_filled(xy(0., 354., W, H - 354.), 0, pal.rail);
        ui.painter().hline(0. ..=W, 354., Stroke::new(1., pal.line));
        let installing = self.payload.is_some();
        let (caption, secondary, main) = match &self.page {
            Page::Running => {
                label(
                    ui.painter(),
                    LEFT,
                    387.,
                    "正在处理，请稍候…",
                    font(13.),
                    pal.muted,
                );
                return;
            }
            Page::Ready if installing => {
                ui.put(
                    xy(LEFT, 369., 272., 36.),
                    egui::Checkbox::new(
                        &mut self.allow_fallback,
                        RichText::new("位置不可写时改用当前用户目录").font(font(13.)),
                    ),
                );
                ("", "取消", "立即安装")
            }
            Page::Ready => ("仅卸载当前用户的轻匣", "取消", "确认卸载"),
            Page::Present if self.previous.is_some() => {
                ("保留现有默认打开方式", "取消", "立即更新")
            }
            Page::Present => ("", "打开卸载器", "启动轻匣"),
            Page::Done(_) if installing => ("", "完成", "启动轻匣"),
            Page::Done(_) | Page::Absent => ("", "", "关闭"),
            Page::Error(_) => ("", "关闭", "返回"),
        };
        label(ui.painter(), LEFT, 387., caption, font(13.), pal.muted);
        if !secondary.is_empty()
            && button(
                ui,
                xy(RIGHT - 228., 368., 98., 38.),
                secondary,
                None,
                Style::Flat,
            )
        {
            if matches!(self.page, Page::Present) && self.previous.is_none() {
                self.execute(ui, "Uninstall.exe");
            } else {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
        }
        let destructive = !installing && matches!(self.page, Page::Ready);
        let clicked = ui
            .scope(|ui| {
                if destructive {
                    let theme = ui.visuals().dark_mode;
                    let paint = ui.painter();
                    let rect = xy(RIGHT - 118., 368., 118., 38.);
                    let response = ui
                        .interact(rect, ui.id().with("uninstall"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand);
                    let highlight = response.hovered() || response.has_focus();
                    paint.rect_filled(
                        rect,
                        6,
                        if highlight {
                            theme::rgb(0xBB334C)
                        } else if theme {
                            theme::rgb(0x942C41)
                        } else {
                            theme::rgb(0xA0273D)
                        },
                    );
                    paint.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        main,
                        title(14.),
                        Color32::WHITE,
                    );
                    response.clicked()
                } else {
                    button(
                        ui,
                        xy(RIGHT - 118., 368., 118., 38.),
                        main,
                        None,
                        Style::Primary,
                    )
                }
            })
            .inner;
        if clicked {
            match &self.page {
                Page::Ready => self.start(ui.ctx()),
                Page::Present if self.previous.is_some() => self.start(ui.ctx()),
                Page::Present | Page::Done(_) if installing => self.execute(ui, "QingBox.exe"),
                Page::Error(_) if self.previous.is_some() => self.page = Page::Present,
                Page::Error(_) => self.page = Page::Ready,
                _ => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
            }
        }
    }
}
fn check(ui: &mut Ui, y: f32, name: &str, note: &str, value: &mut bool) {
    let pal = colors(ui);
    let response = ui
        .interact(
            xy(LEFT, y - 14., WIDTH, 28.),
            ui.id().with(name),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    if response.clicked() {
        *value = !*value;
    }
    let p = ui.painter();
    let rect = center(LEFT + 9., y, 17., 17.);
    if *value {
        p.rect_filled(rect, 4, pal.accent);
        icon(p, rect.center(), Icon::Check, pal.on_accent);
    } else {
        p.rect_stroke(rect, 4, Stroke::new(1., pal.border), StrokeKind::Inside);
    }
    if response.hovered() || response.has_focus() {
        p.rect_stroke(
            rect.expand(2.),
            5,
            Stroke::new(1., pal.accent),
            StrokeKind::Outside,
        );
    }
    label(p, LEFT + 29., y, name, font(14.), pal.ink);
    p.text(
        pos2(RIGHT, y),
        Align2::RIGHT_CENTER,
        note,
        font(12.5),
        pal.muted,
    );
}
fn row(ui: &Ui, y: f32, tag: &str, detail: &str, color: Color32) {
    label(ui.painter(), LEFT, y, tag, font(14.), colors(ui).muted);
    label(ui.painter(), LEFT + 98., y, detail, font(14.), color);
}
fn text_block(ui: &mut Ui, y: f32, height: f32, text: &str, color: Color32) {
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(xy(LEFT, y, WIDTH, height)),
        |ui| {
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    ui.label(RichText::new(text).font(font(14.)).color(color));
                });
        },
    );
}
impl eframe::App for Wizard {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll();
        if self.rx.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        } else if self.rx.is_none() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(theme::palette(ctx.style().visuals.dark_mode).base))
            .show(ctx, |ui| {
                self.caption(ui);
                self.heading(ui);
                self.content(ui);
                self.footer(ui);
            });
    }
}
