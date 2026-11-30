use dioxus::desktop::tao::window::Icon;
use dioxus::desktop::{icon_from_memory, LogicalSize, WindowBuilder};

use crate::app::App;

mod app;
mod components;
mod i18n;
mod services;
mod theme;

fn main() {
    // The same icon as the sidebar logo (assets/app-icon.svg), also used by
    // the bundled desktop entry through `Dioxus.toml`.
    let mut window = WindowBuilder::new()
        .with_maximized(false)
        .with_title("cdx")
        // .with_inner_size(LogicalSize::new(1513.0, 900.0))
        .with_inner_size(LogicalSize::new(1200.0, 900.0))
        .with_min_inner_size(LogicalSize::new(1200.0, 900.0));
    if let Ok(icon) = icon_from_memory::<Icon>(include_bytes!("../assets/app.png")) {
        window = window.with_window_icon(Some(icon));
    }

    dioxus::LaunchBuilder::new()
        .with_cfg(
            dioxus::desktop::Config::default()
                .with_menu(None)
                .with_window(window),
        )
        .launch(App);
}
