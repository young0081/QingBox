use eframe::egui::{Color32, Context, FontId, Stroke, TextStyle, Theme, Ui};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

pub struct Palette {
    pub rail: Color32,
    pub base: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub line: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub primary_hover: Color32,
    pub on_accent: Color32,
    pub error: Color32,
    pub warning: Color32,
    pub success: Color32,
}

pub const GRAPHITE: Palette = Palette {
    rail: rgb(0x17181D),
    base: rgb(0x202127),
    raised: rgb(0x292B33),
    hover: rgb(0x30313B),
    selected: rgb(0x343551),
    ink: rgb(0xF1F2F6),
    muted: rgb(0xA9ADBE),
    line: rgb(0x34363F),
    border: rgb(0x494C5B),
    accent: rgb(0xB3B6FF),
    primary_hover: rgb(0xC5C8FF),
    on_accent: rgb(0x1C1B3B),
    error: rgb(0xFF9398),
    warning: rgb(0xE9BC79),
    success: rgb(0x88D6B1),
};
pub const SILVER: Palette = Palette {
    rail: rgb(0xECEEF3),
    base: rgb(0xF9FAFC),
    raised: Color32::WHITE,
    hover: rgb(0xE6E8F1),
    selected: rgb(0xE0E3FC),
    ink: rgb(0x1E202A),
    muted: rgb(0x5D6477),
    line: rgb(0xDCDFE8),
    border: rgb(0xC8CCD9),
    accent: rgb(0x504BC9),
    primary_hover: rgb(0x413BB4),
    on_accent: Color32::WHITE,
    error: rgb(0xB82D41),
    warning: rgb(0x905A13),
    success: rgb(0x207353),
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &GRAPHITE } else { &SILVER }
}

pub fn colors(ui: &Ui) -> &'static Palette {
    palette(ui.visuals().dark_mode)
}

pub fn configure(ctx: &Context) {
    ctx.set_theme(Theme::Dark);
    for theme in [Theme::Dark, Theme::Light] {
        let pal = palette(theme == Theme::Dark);
        ctx.style_mut_of(theme, |style| {
            let v = &mut style.visuals;
            v.override_text_color = Some(pal.ink);
            v.weak_text_color = Some(pal.muted);
            v.selection.bg_fill = pal.selected;
            v.selection.stroke = Stroke::new(1.5, pal.accent);
            v.window_fill = pal.raised;
            v.window_stroke = Stroke::new(1., pal.border);
            v.extreme_bg_color = pal.base;
            v.faint_bg_color = pal.hover;
            v.panel_fill = pal.base;
            v.widgets.inactive.bg_fill = pal.raised;
            v.widgets.inactive.weak_bg_fill = pal.raised;
            v.widgets.inactive.bg_stroke = Stroke::new(1., pal.border);
            v.widgets.inactive.fg_stroke = Stroke::new(1.5, pal.muted);
            v.widgets.noninteractive.bg_stroke = Stroke::new(1., pal.line);
            v.widgets.noninteractive.fg_stroke = Stroke::new(1., pal.muted);
            for widget in [
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
            ] {
                widget.bg_stroke = Stroke::new(1., pal.accent);
                widget.fg_stroke = Stroke::new(1.5, pal.accent);
                widget.weak_bg_fill = pal.selected;
                widget.bg_fill = pal.hover;
            }
            style
                .text_styles
                .insert(TextStyle::Body, FontId::proportional(14.));
            style
                .text_styles
                .insert(TextStyle::Button, FontId::proportional(14.));
            style.spacing.icon_width = 16.;
            style.spacing.icon_width_inner = 11.;
        });
    }
}

pub fn preference_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("QingBox").join("theme.txt"))
}

pub fn load(path: &Path) -> Theme {
    // 固定长度，只解释本程序写入的外观名称。
    use io::Read;
    let mut bytes = Vec::with_capacity(7);
    let result = fs::File::open(path).and_then(|f| f.take(7).read_to_end(&mut bytes));
    if result.is_ok() && bytes == b"light\n" {
        Theme::Light
    } else {
        Theme::Dark
    }
}

pub fn save(path: &Path, theme: Theme) -> io::Result<()> {
    let Some(parent) = path.parent() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(match theme {
        Theme::Light => b"light\n",
        Theme::Dark => b"dark\n",
    })?;
    file.flush()?;
    file.persist(path)?;
    Ok(())
}
