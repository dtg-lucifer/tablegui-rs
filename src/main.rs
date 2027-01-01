mod backup;
mod codegen;
mod crypto;
mod db;
mod keybindings;
mod mcp;
mod migrate;
mod models;
mod settings;
mod sql_intel;
mod ui;

use gpui_kit::{AppContext as _, Size, TaskExt as _, WindowBounds, WindowOptions, px, size};
use ui::app::AppShell;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--mcp-stdio") {
        // MCP stdio transport uses stdout exclusively for JSON-RPC frames; logs go to stderr.
        tracing_subscriber::fmt().with_writer(std::io::stderr).init();
        let read_only_override = if args.iter().any(|a| a == "--read-only") {
            Some(true)
        } else {
            None
        };
        if let Err(e) = mcp::run_mcp_stdio_blocking(read_only_override) {
            eprintln!("rstablegui --mcp-stdio error: {e:#}");
            std::process::exit(1);
        }
        return;
    }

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
