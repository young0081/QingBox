#![windows_subsystem = "windows"]

#[cfg(windows)]
use qingbox::explorer;
mod ui;
use eframe::egui;

fn main() {
    if let Err(err) = run() {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("轻匣启动失败")
            .set_description(format!("{err:#}"))
            .show();
    }
}

fn run() -> anyhow::Result<()> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    if args.first().is_some_and(|a| a == "--shell") {
        let intent = qingbox_shell::Intent::ALL
            .into_iter()
            .find(|i| args.get(1).is_some_and(|v| v == i.option()))
            .ok_or_else(|| anyhow::anyhow!("无法识别右键操作"))?;
        let selection = qingbox_shell::receive(intent)
            .map_err(|_| anyhow::anyhow!("未收到资源管理器的选中项，请重试。"))?;
        args = std::iter::once(intent.option().into())
            .chain(selection.into_iter().map(|p| p.into_os_string()))
            .collect();
    }
    // Resolve classic DropTarget selections before choosing the very first window.
    let quick = ui::quick::handles(args.first());
    let mut viewport = egui::ViewportBuilder::default().with_decorations(false);
    viewport = if quick {
        viewport
            .with_inner_size(ui::quick::SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_drag_and_drop(false)
    } else {
        viewport
            .with_resizable(true)
            .with_inner_size([900., 570.])
            .with_min_inner_size([680., 500.])
            .with_drag_and_drop(true)
    };
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/qingbox.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        if quick {
            "轻匣进度  ·  QingBox"
        } else {
            "轻匣  ·  QingBox"
        },
        options,
        Box::new(move |cc| {
            if quick {
                cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            }
            #[cfg(windows)]
            if quick {
                qingbox_windows::round_dialog(cc);
            } else {
                qingbox_windows::round_corners(cc);
            }
            Ok(Box::new(ui::Desktop::new(&cc.egui_ctx, args.into_iter())?))
        }),
    )
    .map_err(|error| anyhow::anyhow!("请检查显卡驱动和系统字体。\n{error}"))
}
