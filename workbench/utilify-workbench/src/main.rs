//! Utilify Workbench: a window of data tools, run as its own process so the
//! menu-bar app stays small.
//!
//! The shell (a tool rail, a title band, a command palette) hosts the tools
//! registered in `tools`. Pipeline, the core of CyberChef, is the first:
//! input, a chain of operations, output. The engine is `utilify-chef`.

mod app;
mod engine;
mod fuzzy;
mod inspector;
mod palette;
mod scenes;
mod shell;
mod tex;
mod theme;
mod tools;
mod widgets;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    // Headless runs (`--snap`) draw to a file and may run beside a real
    // window, so only a real window takes the lock.
    let headless = std::env::args().any(|a| a == "--snap");
    let _lock = if headless {
        None
    } else {
        // One workbench at a time: a second launch leaves the first alone.
        match utilify_core::workbench::claim() {
            Some(lock) => Some(lock),
            None => {
                log::info!("The workbench is already running");
                return;
            }
        }
    };
    log::info!("Starting {} Workbench", utilify_core::PRODUCT_NAME);

    let app = app::build();
    // The app bundle is a menu-bar agent (LSUIElement); this window wants
    // a Dock icon and the menu bar while it's open.
    app.handle().set_dock_icon(true);
    app.run();
}
