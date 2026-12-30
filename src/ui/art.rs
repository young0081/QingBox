use anyhow::{Context as _, Result};
use eframe::egui::*;
#[cfg(not(windows))]
use std::{path::PathBuf, sync::OnceLock};

use super::theme::{self, colors};

pub struct Images {
    pub logo: TextureHandle,
    pub cover: TextureHandle,
}

pub fn init(ctx: &Context, compact: bool) -> Result<Images> {
    #[cfg(not(windows))]
    let base = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
        .join("Fonts");
    let mut fonts = FontDefinitions::default();
    #[cfg(windows)]
    let regular = qingbox_windows::system_font().context("请先安装系统中文字体")?;
    #[cfg(not(windows))]
    static REGULAR: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    #[cfg(not(windows))]
    let regular = REGULAR
        .get_or_init(|| {
            [
                "msyh.ttc",
                "Deng.ttf",
                "simhei.ttf",
                "simsun.ttc",
                "msjh.ttc",
            ]
            .iter()
            .find_map(|file| std::fs::read(base.join(file)).ok())
        })
        .as_deref()
        .context("请先安装系统中文字体")?;
    fonts
        .font_data
        .insert("cn".into(), FontData::from_static(regular).into());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "cn".into());
    }
    let bold = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .insert(FontFamily::Name("title".into()), bold);
    ctx.set_fonts(fonts);
    theme::configure(ctx);
    let load = |name, bytes: &[u8]| -> Result<TextureHandle> {
        let data = eframe::icon_data::from_png_bytes(bytes)?;
        let image =
            ColorImage::from_rgba_unmultiplied([data.width as _, data.height as _], &data.rgba);
        Ok(ctx.load_texture(name, image, TextureOptions::LINEAR))
    };
    let logo = load("brand", include_bytes!("../../assets/qingbox.png"))?;
    let cover = if compact {
        logo.clone()
    } else {
        load("box", include_bytes!("../../assets/unpack.png"))?
    };
    Ok(Images { logo, cover })
}

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn title(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("title".into()))
}
pub fn xy(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub fn center(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_center_size(pos2(x, y), vec2(w, h))
}

pub fn draw_image(p: &Painter, texture: &TextureHandle, rect: Rect) {
    p.image(texture.id(), rect, xy(0., 0., 1., 1.), Color32::WHITE);
}

pub fn label(p: &Painter, x: f32, y: f32, text: &str, font: FontId, color: Color32) {
    if matches!(font.family, FontFamily::Name(_)) {
        p.text(
            pos2(x + 1. / p.pixels_per_point(), y),
            Align2::LEFT_CENTER,
            text,
            font.clone(),
            color,
        );
    }
    p.text(pos2(x, y), Align2::LEFT_CENTER, text, font, color);
}

pub fn clipped(ui: &Ui, bounds: Rect, text: &str, face: FontId, color: Color32) {
    if !bounds.is_positive() {
        return;
    }
    let p = ui.painter();
    let galley = p.layout_no_wrap(text.to_owned(), face, color);
    let crop = galley.size().x > bounds.width();
    let end = if crop {
        bounds.right() - 18.
    } else {
        bounds.right()
    };
    let pos = pos2(bounds.left(), bounds.center().y - galley.size().y / 2.);
    p.with_clip_rect(bounds.with_max_x(end))
        .galley(pos, galley, color);
    if crop {
        label(p, end, bounds.center().y, "…", font(14.), color);
        ui.interact(bounds, ui.id().with(("full", text)), Sense::hover())
            .on_hover_text(text);
    }
}

#[derive(Clone, Copy)]
pub enum Icon {
    Down,
    Up,
    Stack,
    Moon,
    Sun,
    Plus,
    Folder,
    Help,
    Sponsor,
    #[cfg(windows)]
    Menu,
    File,
    Check,
    Search,
    Archive,
    Settings,
    Picture,
    Text,
    Code,
}

pub fn file_icon(name: &str) -> Icon {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if super::ARCHIVE_EXTENSIONS.contains(&ext.as_str()) {
        return Icon::Archive;
    }
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" => Icon::Picture,
        "rs" | "py" | "cpp" | "c" | "css" | "js" | "json" | "html" | "xml" | "toml" | "yaml"
        | "ts" => Icon::Code,
        "txt" | "md" | "log" | "doc" | "docx" | "pdf" | "ini" | "csv" => Icon::Text,
        _ => Icon::File,
    }
}

pub fn icon(p: &Painter, at: Pos2, kind: Icon, color: Color32) {
    let stroke = Stroke::new(1.45, color);
    let path = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| at + vec2(x, y)).collect(),
            stroke,
        ));
    };
    match kind {
        Icon::Settings => {
            for (y, x) in [(-5., -3.), (0., 4.), (5., -1.)] {
                path(&[(-8., y), (x - 2., y)]);
                path(&[(x + 2., y), (8., y)]);
                p.circle_stroke(at + vec2(x, y), 1.8, stroke);
            }
        }
        Icon::Picture => {
            p.rect_stroke(
                Rect::from_center_size(at, vec2(16., 14.)),
                3,
                stroke,
                StrokeKind::Inside,
            );
            p.circle_filled(at + vec2(-3., -3.), 1.4, color);
            path(&[(-7., 4.), (-3., 0.), (0., 3.), (4., -1.), (7., 2.)]);
        }
        Icon::Text => {
            p.rect_stroke(
                Rect::from_center_size(at, vec2(13., 16.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            for y in [-3., 0., 3.] {
                path(&[(-3., y), (if y > 2. { 1. } else { 3. }, y)]);
            }
        }
        Icon::Code => {
            path(&[(-4., -4.), (-8., 0.), (-4., 4.)]);
            path(&[(4., -4.), (8., 0.), (4., 4.)]);
            path(&[(-2., 7.), (2., -7.)]);
        }
        Icon::Sun => {
            p.circle_stroke(at, 3.6, stroke);
            for i in 0..8 {
                let v = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                p.line_segment([at + 6. * v, at + 8. * v], stroke);
            }
        }
        Icon::Moon => {
            let mut points = Vec::with_capacity(40);
            for i in 0..=24 {
                let t = -1.72 - i as f32 * 4.41 / 24.;
                points.push(at + Vec2::angled(t) * 7.8);
            }
            let start = points[0];
            let end = points[24];
            for i in 1..=15 {
                let t = i as f32 / 15.;
                let s = 1. - t;
                let mid = at + vec2(-3.4, 3.4);
                points.push(pos2(
                    end.x * s * s + mid.x * 2. * s * t + start.x * t * t,
                    end.y * s * s + mid.y * 2. * s * t + start.y * t * t,
                ));
            }
            p.add(Shape::line(points, stroke));
        }
        Icon::Stack => {
            path(&[(-8., -4.), (0., -8.), (8., -4.), (0., 0.), (-8., -4.)]);
            for y in [0., 4.] {
                path(&[(-8., y), (0., y + 4.), (8., y)]);
            }
        }
        Icon::Up => {
            path(&[(0., 3.), (0., -8.)]);
            path(&[(-4.5, -3.), (0., -7.5), (4.5, -3.)]);
            path(&[(-8., 2.), (-8., 7.), (8., 7.), (8., 2.)]);
        }
        Icon::Down => {
            path(&[(0., -8.), (0., 3.)]);
            path(&[(-4.5, -1.), (0., 3.5), (4.5, -1.)]);
            path(&[(-8., 2.), (-8., 7.), (8., 7.), (8., 2.)]);
        }
        Icon::Plus => {
            path(&[(-7., 0.), (7., 0.)]);
            path(&[(0., -7.), (0., 7.)]);
        }
        Icon::Folder => {
            path(&[
                (-8., 6.),
                (-8., -6.),
                (-2., -6.),
                (0., -4.),
                (8., -4.),
                (8., 6.),
                (-8., 6.),
            ]);
            path(&[(-8., -1.), (8., -1.)]);
        }
        #[cfg(windows)]
        Icon::Menu => {
            p.rect_stroke(center(at.x, at.y, 16., 14.), 2, stroke, StrokeKind::Middle);
            for y in [-3., 0., 3.] {
                p.circle_filled(at + vec2(-4.5, y), 0.9, color);
                path(&[(-1.5, y), (4.5, y)]);
            }
        }
        Icon::Sponsor => {
            for side in [-1., 1.] {
                path(&[
                    (0., -4.),
                    (1.5 * side, -5.6),
                    (3.5 * side, -6.3),
                    (5.6 * side, -6.),
                    (7.3 * side, -4.5),
                    (8. * side, -2.4),
                    (7.6 * side, -0.2),
                    (6.1 * side, 1.9),
                    (0., 7.),
                ]);
            }
        }
        Icon::Help => {
            p.circle_stroke(at, 8., stroke);
            p.text(
                at - vec2(0., 0.6),
                Align2::CENTER_CENTER,
                "?",
                title(13.),
                color,
            );
        }
        Icon::File | Icon::Archive => {
            path(&[
                (-6., 8.),
                (-6., -8.),
                (2., -8.),
                (6., -4.),
                (6., 8.),
                (-6., 8.),
            ]);
            path(&[(2., -8.), (2., -4.), (6., -4.)]);
            if matches!(kind, Icon::Archive) {
                path(&[(-1., -8.), (-1., 1.)]);
                p.rect_filled(center(at.x - 1., at.y + 2., 4., 5.), 1, color);
            }
        }
        Icon::Check => path(&[(-6., 0.), (-2., 4.), (6., -5.)]),

        Icon::Search => {
            p.circle_stroke(at - vec2(1.8, 1.8), 5.2, stroke);
            path(&[(2., 2.), (7., 7.)]);
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
pub enum Style {
    Primary,
    Outline,
    Flat,
    Disabled,
    Active,
}

pub fn button(ui: &mut Ui, rect: Rect, text: &str, glyph: Option<Icon>, style: Style) -> bool {
    button_with_hint(ui, rect, text, glyph, style, "")
}

pub fn button_with_hint(
    ui: &mut Ui,
    rect: Rect,
    text: &str,
    glyph: Option<Icon>,
    style: Style,
    hint: &str,
) -> bool {
    let enabled = style != Style::Disabled && ui.is_enabled();
    let response = ui.interact(
        rect,
        ui.auto_id_with(text),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    ui.skip_ahead_auto_ids(1);
    let hovered = enabled && response.hovered();
    let p = ui.painter();
    let pal = colors(ui);
    let (fill, fg) = match style {
        Style::Primary => (
            if hovered {
                pal.primary_hover
            } else {
                pal.accent
            },
            pal.on_accent,
        ),
        Style::Disabled => (pal.hover, pal.muted),
        Style::Outline => (if hovered { pal.hover } else { pal.raised }, pal.ink),
        Style::Active => (
            if hovered {
                pal.selected
            } else {
                Color32::TRANSPARENT
            },
            pal.accent,
        ),
        Style::Flat => {
            if hovered {
                (pal.hover, pal.ink)
            } else {
                (Color32::TRANSPARENT, pal.muted)
            }
        }
    };
    let fill = if response.is_pointer_button_down_on() {
        fill.gamma_multiply(0.85)
    } else {
        fill
    };
    p.rect_filled(rect, 6, fill);
    if style == Style::Outline {
        p.rect_stroke(
            rect,
            6,
            Stroke::new(1., if hovered { pal.accent } else { pal.border }),
            StrokeKind::Inside,
        );
    }
    if response.has_focus() {
        p.rect_stroke(
            rect.expand(2.),
            7,
            Stroke::new(1.5, pal.accent),
            StrokeKind::Outside,
        );
    }
    let size = if rect.height() < 36. { 13. } else { 14. };
    let face = if matches!(style, Style::Active | Style::Primary) {
        title(size)
    } else {
        font(size)
    };
    let galley = p.layout_no_wrap(text.to_owned(), face, fg);
    let offset = if glyph.is_some() && !text.is_empty() {
        12.
    } else {
        0.
    };
    let c = rect.center();
    if let Some(g) = glyph {
        icon(p, c - vec2(galley.size().x / 2. + offset / 3., 0.), g, fg);
    }
    let pos = c - galley.size() / 2. + vec2(offset, 0.);
    if matches!(style, Style::Primary | Style::Active) {
        p.galley(
            pos + vec2(1. / p.pixels_per_point(), 0.),
            galley.clone(),
            fg,
        );
    }
    p.galley(pos, galley, fg);
    if enabled {
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if !hint.is_empty() {
            response.on_hover_text(hint).clicked()
        } else {
            response.clicked()
        }
    } else {
        false
    }
}
