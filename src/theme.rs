use dioxus::prelude::*;

/// `app_settings` key that stores the selected theme.
pub const THEME_SETTING_KEY: &str = "ui_theme";

const BASE_STYLES: &str = concat!(
    include_str!("../assets/themes/base.css"),
    "\n",
    include_str!("../assets/themes/default.css")
);
const GNOME_LIGHT_STYLES: &str = include_str!("../assets/themes/gnome-light.css");
const GNOME_DARK_STYLES: &str = include_str!("../assets/themes/gnome-dark.css");
const MATERIAL3_STYLES: &str = concat!(
    include_str!("../assets/themes/gnome-light.css"),
    "\n",
    include_str!("../assets/themes/material3.css")
);
const MATERIAL4_STYLES: &str = concat!(
    include_str!("../assets/themes/gnome-light.css"),
    "\n",
    include_str!("../assets/themes/material4.css")
);
const MACOS_LIGHT_STYLES: &str = concat!(
    include_str!("../assets/themes/gnome-light.css"),
    "\n",
    include_str!("../assets/themes/macos-light.css")
);
const MACOS_DARK_STYLES: &str = concat!(
    include_str!("../assets/themes/gnome-dark.css"),
    "\n",
    include_str!("../assets/themes/macos-dark.css")
);

/// Available application themes. `Dark` is the look the app shipped with.
/// The GNOME variants follow Adwaita, `Material 3` and `Material 4` follow
/// Google-style Material schemes, and the `Macos*` variants follow macOS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    GnomeLight,
    GnomeDark,
    Material3,
    Material4,
    MacosLight,
    MacosDark,
}

impl Theme {
    pub const ALL: [Theme; 7] = [
        Theme::Dark,
        Theme::GnomeLight,
        Theme::GnomeDark,
        Theme::Material3,
        Theme::Material4,
        Theme::MacosLight,
        Theme::MacosDark,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::GnomeLight => "gnome-light",
            Theme::GnomeDark => "gnome-dark",
            Theme::Material3 => "material-3",
            Theme::Material4 => "material-4",
            Theme::MacosLight => "macos-light",
            Theme::MacosDark => "macos-dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::Dark => "Dark",
            Theme::GnomeLight => "GNOME Light",
            Theme::GnomeDark => "GNOME Dark",
            Theme::Material3 => "Material 3",
            Theme::Material4 => "Material 4",
            Theme::MacosLight => "macOS Light",
            Theme::MacosDark => "macOS Dark",
        }
    }

    /// Unknown or missing values fall back to the default theme, so a database
    /// written by a newer build never leaves the window unstyled. The old
    /// `gnome` key keeps resolving to the light variant and `material` keeps
    /// resolving to Material 4, which is what it selected before Material 3
    /// was introduced.
    pub fn from_key(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "gnome-light" | "gnome" => Theme::GnomeLight,
            "gnome-dark" => Theme::GnomeDark,
            "material-3" | "material3" => Theme::Material3,
            "material" | "material-4" | "material4" => Theme::Material4,
            "macos-light" | "macos" | "mac" => Theme::MacosLight,
            "macos-dark" => Theme::MacosDark,
            _ => Theme::Dark,
        }
    }
}

/// Injects the shared stylesheets plus the selected theme skin.
///
/// The app's original dark theme needs no extra CSS: its colours live in the
/// base stylesheets.
#[component]
pub fn ThemeStyles(theme: Theme) -> Element {
    let solid_font = asset!("/assets/fontawesome/webfonts/fa-solid-900.woff2");
    let regular_font = asset!("/assets/fontawesome/webfonts/fa-regular-400.woff2");
    let brands_font = asset!("/assets/fontawesome/webfonts/fa-brands-400.woff2");
    let compatibility_font = asset!("/assets/fontawesome/webfonts/fa-v4compatibility.woff2");
    let theme_styles = match theme {
        Theme::Dark => "",
        Theme::GnomeLight => GNOME_LIGHT_STYLES,
        Theme::GnomeDark => GNOME_DARK_STYLES,
        Theme::Material3 => MATERIAL3_STYLES,
        Theme::Material4 => MATERIAL4_STYLES,
        Theme::MacosLight => MACOS_LIGHT_STYLES,
        Theme::MacosDark => MACOS_DARK_STYLES,
    };

    rsx! {
        document::Link {
            rel: "stylesheet",
            href: asset!("/assets/fontawesome/css/all.min.css"),
        }
        document::Link {
            rel: "stylesheet",
            href: "https://fonts.googleapis.com/css2?family=Inter:wght@300;400;500;600;700&family=Roboto:wght@300;400;500;600;700&display=swap",
        }
        style { "{BASE_STYLES}" }
        style { "{theme_styles}" }
        style {
            "@font-face {{ font-family: 'Font Awesome 6 Free'; font-style: normal; font-weight: 400; font-display: block; src: url('{regular_font}') format('woff2'); }}
            @font-face {{ font-family: 'Font Awesome 6 Free'; font-style: normal; font-weight: 900; font-display: block; src: url('{solid_font}') format('woff2'); }}
            @font-face {{ font-family: 'Font Awesome 6 Brands'; font-style: normal; font-weight: 400; font-display: block; src: url('{brands_font}') format('woff2'); }}
            @font-face {{ font-family: 'FontAwesome'; font-style: normal; font-weight: 400; font-display: block; src: url('{compatibility_font}') format('woff2'); }}"
        }
    }
}
