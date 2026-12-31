mod codegen;
mod crypto;
mod db;
mod mcp;
mod migrate;
mod models;
mod settings;
mod sql_intel;
mod ui;

use gpui_kit::{AppContext as _, Size, TaskExt as _, WindowBounds, WindowOptions, px, size};
use ui::app::AppShell;

fn main() {
    tracing_subscriber::fmt().init();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            let bounds = WindowBounds::centered(None, size(px(1280.), px(820.)), cx);
            let options = WindowOptions {
                window_bounds: Some(bounds),
                window_min_size: Some(Size {
                    width: px(920.),
                    height: px(600.),
                }),
                titlebar: Some(gpui_kit::TitlebarOptions {
                    title: Some("rstablegui".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| AppShell::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}
