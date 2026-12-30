//! Native window commands stay outside the disabled archive task controls.
use super::{
    Desktop, Mode,
    art::*,
    theme::{self, colors},
};
use eframe::egui::{
    self, Area, Color32, Context, CursorIcon, Order, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, Theme, Ui, ViewportCommand, pos2, vec2, viewport::ResizeDirection,
};

pub(super) const CAPTION: f32 = 40.;
const CONTROL: f32 = 46.;
const EDGE: f32 = 5.;
const SPONSOR_URL: &str = "https://afdian.com/a/qnqinghe?utm_source=copylink&utm_medium=link";

pub(super) fn rail_width(width: f32) -> f32 {
    if width < 800. { 64. } else { 166. }
}

fn resize_hit(r: Rect, point: Pos2) -> Option<(ResizeDirection, CursorIcon)> {
    use ResizeDirection::*;
    if !r.contains(point) {
        return None;
    }
    let x = point.x - r.left();
    let y = point.y - r.top();
    let right = r.width() - x;
    let bottom = r.height() - y;
    if x.min(y).min(right).min(bottom) >= EDGE {
        return None;
    }
    let corner = 11.;
    Some(
        match (x < corner, right < corner, y < corner, bottom < corner) {
            (true, _, true, _) => (NorthWest, CursorIcon::ResizeNwSe),
            (_, true, true, _) => (NorthEast, CursorIcon::ResizeNeSw),
            (true, _, _, true) => (SouthWest, CursorIcon::ResizeNeSw),
            (_, true, _, true) => (SouthEast, CursorIcon::ResizeNwSe),
            _ if y < EDGE => (North, CursorIcon::ResizeVertical),
            _ if bottom < EDGE => (South, CursorIcon::ResizeVertical),
            _ if x < EDGE => (West, CursorIcon::ResizeHorizontal),
            _ => (East, CursorIcon::ResizeHorizontal),
        },
    )
}

impl Desktop {
    pub(super) fn window_controls(&mut self, ctx: &Context) {
        let bounds = ctx.content_rect();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let inset = if maximized { 0. } else { EDGE };
        let start = bounds.right() - 3. * CONTROL;
        let resize = ctx.input(|i| {
            if maximized {
                return None;
            }
            let point = if i.pointer.primary_pressed() {
                i.pointer.press_origin().or_else(|| i.pointer.hover_pos())
            } else {
                i.pointer.hover_pos()
            };
            resize_hit(bounds, point?)
        });
        if let Some((dir, cursor)) = resize {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
            }
        }

        // 自绘标题栏在应用弹窗之上。拖动交给系统，点击释放后才能判定双击。
        Area::new("caption".into())
            .order(Order::Foreground)
            .fixed_pos(bounds.min)
            .movable(false)
            .constrain(false)
            .sense(Sense::hover())
            .show(ctx, |ui| {
                ui.set_min_size(vec2(bounds.width(), CAPTION));
                let head = xy(inset, inset, start - inset, CAPTION - inset);
                let drag = ui.interact(head, ui.id().with("drag"), Sense::click_and_drag());
                if drag.double_clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                } else if drag.drag_started_by(PointerButton::Primary)
                    && ctx.input(|i| i.pointer.primary_down())
                {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                let pal = colors(ui);
                for (index, hint) in ["最小化", if maximized { "还原" } else { "最大化" }, "关闭"]
                    .into_iter()
                    .enumerate()
                {
                    let r = xy(start + index as f32 * CONTROL, 0., CONTROL, CAPTION);
                    let target = r.intersect(bounds.shrink(inset));
                    let response = ui
                        .interact(target, ui.id().with(index), Sense::click())
                        .on_hover_text(hint);
                    let p = ui.painter();
                    let hover = response.hovered() || response.has_focus();
                    let close = index == 2;
                    if hover {
                        p.rect_filled(
                            r,
                            0,
                            if close {
                                theme::rgb(0xC52D43)
                            } else {
                                pal.hover
                            },
                        );
                    }
                    let color = if hover && close {
                        Color32::WHITE
                    } else if hover {
                        pal.ink
                    } else {
                        pal.muted
                    };
                    let stroke = Stroke::new(1.2, color);
                    let c = r.center();
                    match index {
                        0 => {
                            p.hline(c.x - 5.5..=c.x + 5.5, c.y, stroke);
                        }
                        1 => {
                            let side = if maximized { 8.5 } else { 10. };
                            if maximized {
                                let back = center(c.x + 1.5, c.y - 1.5, side, side);
                                p.add(egui::Shape::line(
                                    vec![
                                        back.left_top() + vec2(0., 3.),
                                        back.left_top(),
                                        back.right_top(),
                                        back.right_bottom(),
                                        back.right_bottom() - vec2(3., 0.),
                                    ],
                                    stroke,
                                ));
                            }
                            let offset = if maximized { 1.5 } else { 0. };
                            p.rect_stroke(
                                center(c.x - offset, c.y + offset, side, side),
                                1,
                                stroke,
                                StrokeKind::Middle,
                            );
                        }
                        _ => {
                            for dx in [-5., 5.] {
                                let delta = vec2(dx, 5.);
                                p.line_segment([c - delta, c + delta], stroke);
                            }
                        }
                    }
                    if response.clicked() && resize.is_none() {
                        match index {
                            0 => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                            1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                            _ => self.request_close(),
                        }
                    }
                }
            });
    }

    pub(super) fn navigation(&mut self, ui: &mut Ui, width: f32, h: f32) {
        let pal = colors(ui);
        let compact = width < 100.;
        let p = ui.painter().clone();
        p.rect_filled(xy(0., 0., width, h), 0, pal.rail);
        let cx = if compact { width / 2. } else { 35. };
        draw_image(&p, &self.art.logo, center(cx, 35., 30., 30.));
        if !compact {
            label(&p, 57., 34., "轻匣", title(19.), pal.ink);
            label(&p, 101., 36., "QingBox", font(11.), pal.muted);
        }
        ui.add_enabled_ui(self.running.is_none(), |ui| {
            for (i, (mode, text, glyph)) in [
                (Mode::Extract, "解压文件", Icon::Down),
                (Mode::Batch, "批量解压", Icon::Stack),
                (Mode::Pack, "压缩文件", Icon::Up),
            ]
            .into_iter()
            .enumerate()
            {
                let active = self.mode == mode;
                if nav_item(ui, width, 98. + i as f32 * 48., text, glyph, active) && !active {
                    self.switch_mode(mode);
                }
            }
            if nav_item(ui, width, h - 216., "爱发电赞助", Icon::Sponsor, false) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(SPONSOR_URL));
            }
            if nav_item(
                ui,
                width,
                h - 172.,
                "偏好设置",
                Icon::Settings,
                self.settings.is_some(),
            ) {
                self.settings = Some(crate::ui::settings::Dialog::new(self.prefs));
            }
            #[cfg(windows)]
            if nav_item(
                ui,
                width,
                h - 128.,
                "右键菜单",
                Icon::Menu,
                self.menu.is_some(),
            ) {
                self.menu = Some(super::menu::Dialog::new(&self.ctx));
            }
            if nav_item(ui, width, h - 84., "使用帮助", Icon::Help, false) {
                self.help = true;
            }
        });
        let (name, glyph, next) = if ui.visuals().dark_mode {
            ("浅色外观", Icon::Sun, Theme::Light)
        } else {
            ("深色外观", Icon::Moon, Theme::Dark)
        };
        if nav_item(ui, width, h - 40., name, glyph, false) {
            self.ctx.set_theme(next);
            self.ctx.request_repaint();
            if let Some(file) = &self.theme_file
                && theme::save(file, next).is_err()
            {
                self.error = Some("外观已切换，但未能保存偏好。下次启动将使用原来的配色。".into());
            }
        }
    }
}

fn nav_item(ui: &mut Ui, width: f32, y: f32, text: &str, glyph: Icon, active: bool) -> bool {
    let pal = colors(ui);
    let compact = width < 100.;
    let rect = center(width / 2., y, if compact { 42. } else { width - 24. }, 40.);
    let mut resp = ui.interact(rect, ui.id().with(text), Sense::click());
    let sponsor = matches!(glyph, Icon::Sponsor);
    if sponsor {
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Link, resp.enabled(), text)
        });
        resp = resp.on_hover_text("爱发电赞助 · 用默认浏览器打开 afdian.com");
    } else if compact {
        resp = resp.on_hover_text(text);
    }
    let p = ui.painter();
    let fg = if active {
        pal.accent
    } else if resp.hovered() {
        pal.ink
    } else {
        pal.muted
    };
    if active || resp.hovered() {
        p.rect_filled(rect, 7, if active { pal.selected } else { pal.hover });
    }
    if resp.has_focus() {
        p.rect_stroke(rect, 7, Stroke::new(1.5, pal.accent), StrokeKind::Inside);
    }
    icon(
        p,
        pos2(if compact { width / 2. } else { 35. }, y),
        glyph,
        if sponsor { pal.accent } else { fg },
    );
    if !compact {
        label(
            p,
            57.,
            y,
            text,
            if active { title(14.) } else { font(14.) },
            fg,
        );
        if sponsor {
            let tip = pos2(rect.right() - 13., y - 4.);
            let stroke = Stroke::new(1.3, fg);
            p.line_segment([tip + vec2(-8., 8.), tip], stroke);
            p.add(egui::Shape::line(
                vec![tip - vec2(7., 0.), tip, tip + vec2(0., 7.)],
                stroke,
            ));
        }
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
