//! Decode untrusted bytes on the archive thread. Only pixels or plain text reach the UI.
use super::{Desktop, art::*, theme::palette, view::dialog_shell};
use anyhow::{Result, ensure};
use eframe::egui::{self, ColorImage, Context, RichText, ScrollArea, TextureHandle, vec2};
use image::{ImageFormat, ImageReader, Limits};
use std::{fmt::Write as _, io::Cursor};

pub(super) enum Content {
    Text(String, &'static str),
    Pixels(ColorImage, String),
}

pub(super) struct Inspector {
    name: String,
    content: Content,
    texture: Option<TextureHandle>,
}

impl Inspector {
    pub(super) fn decode(name: String, data: &[u8]) -> Result<Self> {
        let content =
            if let Ok(fmt @ (ImageFormat::Jpeg | ImageFormat::Png)) = image::guess_format(data) {
                let mut limits = Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(8192);
                limits.max_alloc = Some(64 << 20);
                let reader = || {
                    let mut r = ImageReader::with_format(Cursor::new(data), fmt);
                    r.limits(limits.clone());
                    r
                };
                let (w, h) = reader().into_dimensions()?;
                ensure!(
                    w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 12_000_000,
                    "图片像素过多，请解压后查看"
                );
                let img = reader().decode()?;
                let small = if w.max(h) > 1600 {
                    img.thumbnail(1600, 1600)
                } else {
                    img
                }
                .into_rgba8();
                Content::Pixels(
                    ColorImage::from_rgba_unmultiplied(
                        [small.width() as usize, small.height() as usize],
                        small.as_raw(),
                    ),
                    format!("{w} × {h} px"),
                )
            } else {
                plain(data, &name)
            };
        Ok(Self {
            name,
            content,
            texture: None,
        })
    }
}

fn plain(data: &[u8], name: &str) -> Content {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut sample = &data[..data.len().min(64 * 1024)];
    let mut kind = "UTF-8";
    let text = if let Some((enc, skip)) = encoding_rs::Encoding::for_bom(sample) {
        kind = enc.name();
        Some(enc.decode_without_bom_handling(&sample[skip..]).0)
    } else if sample.contains(&0) {
        None
    } else {
        if let Err(e) = std::str::from_utf8(sample)
            && e.error_len().is_none()
            && data.len() > sample.len()
        {
            sample = &sample[..e.valid_up_to()];
        }
        if let Ok(s) = std::str::from_utf8(sample) {
            Some(s.into())
        } else if matches!(ext.as_str(), "txt" | "md" | "ini" | "csv" | "log") {
            kind = "GBK";
            encoding_rs::GBK.decode_without_bom_handling_and_without_replacement(sample)
        } else {
            None
        }
    };
    if let Some(s) = text
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        let mut value: String = s.chars().take(16384).collect();
        if value.len() < s.len() || data.len() > sample.len() {
            value.push_str("\n… 仅显示开头部分");
        }
        return Content::Text(value, kind);
    }
    let mut value = String::new();
    for (i, row) in data.chunks(16).take(32).enumerate() {
        let _ = write!(&mut value, "{:04X}   ", i * 16);
        for b in row {
            let _ = write!(&mut value, "{b:02X} ");
        }
        value.push('\n');
    }
    Content::Text(value, "十六进制 · 前 512 字节")
}

impl Desktop {
    pub(super) fn inspect_popup(&mut self, ctx: &Context) {
        let pal = palette(ctx.style().visuals.dark_mode);
        let Some(file) = &mut self.inspector else {
            return;
        };
        let width = (ctx.content_rect().width() - 116.).clamp(360., 760.);
        let height = (ctx.content_rect().height() - 218.).clamp(100., 560.);
        let popup = dialog_shell("inspect", pal).show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 10.;
            ui.add(egui::Label::new(RichText::new(&file.name).font(title(16.))).truncate())
                .on_hover_text(&file.name);
            ui.separator();
            let mut hint = "";
            ui.allocate_ui(vec2(width, height), |ui| match &mut file.content {
                Content::Text(s, fmt) => {
                    hint = fmt;
                    ScrollArea::vertical()
                        .id_salt("viewer")
                        .max_height(height)
                        .show(ui, |ui| {
                            let mut text = RichText::new(s.as_str()).color(pal.ink);
                            if fmt.starts_with("十六") {
                                text = text.monospace();
                            }
                            ui.add(egui::Label::new(text).selectable(true).wrap());
                        });
                }
                Content::Pixels(pixels, desc) => {
                    hint = desc;
                    let t = file.texture.get_or_insert_with(|| {
                        ctx.load_texture("archive-image", pixels.clone(), Default::default())
                    });
                    let dim = t.size_vec2();
                    let scale = (width / dim.x).min(height / dim.y).min(1.);
                    let (canvas, _) =
                        ui.allocate_exact_size(vec2(width, dim.y * scale), egui::Sense::hover());
                    let rect = egui::Rect::from_center_size(canvas.center(), dim * scale);
                    draw_image(&ui.painter().with_clip_rect(canvas), t, rect);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("只读预览    {hint}"))
                        .color(pal.muted)
                        .size(13.),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_sized([88., 30.], egui::Button::new("关闭"))
                        .clicked()
                })
                .inner
            })
            .inner
        });
        if popup.inner || popup.should_close() {
            self.inspector = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn untrusted_text_is_bounded_and_binary_is_not_executed() {
        assert!(matches!(plain(b"MZ\x00\x01","a.exe"),Content::Text(_,s) if s.starts_with("十六")));
        assert!(matches!(plain(&[b'a';102400],"a.txt"),Content::Text(s,_) if s.len()<17000));
        assert!(
            matches!(plain(&[0xd6,0xd0,0xce,0xc4],"a.txt"),Content::Text(s,"GBK") if s=="中文")
        );
        assert!(matches!(plain(b"\xff\xfeX\x00","a.txt"),Content::Text(s,"UTF-16LE") if s=="X"));
    }
}
