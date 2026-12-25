//! Themed dropdown used everywhere the UI needs a single choice.
//!
//! A native `<select>` renders its option list with the operating system's
//! own widget, so it cannot follow the app's glass/GNOME styling. This
//! component draws the trigger and the option list itself, giving every page
//! the same dropdown look while keeping a simple `value`/`onchange` API.

use std::sync::atomic::{AtomicU64, Ordering};

use dioxus::prelude::*;

static SELECT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// One entry in a [`Select`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    /// Optional text aligned to the far right, such as a node's latency.
    pub trailing: Option<String>,
}

impl SelectOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            trailing: None,
        }
    }

    pub fn with_trailing(mut self, trailing: impl Into<String>) -> Self {
        self.trailing = Some(trailing.into());
        self
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct SelectProps {
    /// The currently selected value.
    pub value: String,
    /// Rows shown when the dropdown opens.
    pub options: Vec<SelectOption>,
    /// Called with the option's value after the user picks a row.
    pub onchange: EventHandler<String>,
    #[props(default)]
    pub id: String,
    /// Extra classes for the trigger, so existing width/padding rules keep
    /// working (e.g. `setting-select`, `proxy-sort-select`).
    #[props(default)]
    pub class: String,
    #[props(default)]
    pub title: String,
    #[props(default)]
    pub aria_label: String,
    #[props(default)]
    pub disabled: bool,
    /// Shown when the current value matches no option (or is empty).
    #[props(default)]
    pub placeholder: String,
}

/// A styled single-choice dropdown.
#[component]
pub fn Select(props: SelectProps) -> Element {
    // The wrapper needs a stable id so the placement probe can measure it.
    let wrapper_id = use_hook(|| {
        format!(
            "app-select-{}",
            SELECT_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        )
    });
    let measure_id = wrapper_id.clone();
    let mut open = use_signal(|| false);
    // Which direction the option list opens in. Measured against the window
    // whenever the dropdown is opened, so a select near the bottom of the
    // page (the failover "add to chain" row, for example) flips upward
    // instead of running off-screen.
    let mut drop_up = use_signal(|| false);
    let mut measured = use_signal(|| false);
    let onchange = props.onchange;
    let disabled = props.disabled;
    let value = props.value.clone();
    // Rough height of the option list, used to decide whether it fits below
    // the trigger. One row is about 34px; the menu is capped by CSS at 320px.
    let estimated_menu_height = (props.options.len().min(9) as f64 * 34.0 + 18.0).min(320.0);
    let current_trailing = props
        .options
        .iter()
        .find(|option| option.value == value)
        .and_then(|option| option.trailing.clone());
    let current_label = props
        .options
        .iter()
        .find(|option| option.value == value)
        .map(|option| option.label.clone())
        .unwrap_or_else(|| props.placeholder.clone());
    let trigger_class = if props.class.is_empty() {
        "app-select-trigger".to_string()
    } else {
        format!("app-select-trigger {}", props.class)
    };
    let wrapper_class = if open() {
        "app-select open"
    } else {
        "app-select"
    };
    let menu_class = if !measured() {
        "app-select-menu is-measuring"
    } else if drop_up() {
        "app-select-menu drop-up"
    } else {
        "app-select-menu"
    };

    rsx! {
        div { id: "{wrapper_id}", class: "{wrapper_class}",
            button {
                r#type: "button",
                id: if !props.id.is_empty() { props.id.clone() },
                class: "{trigger_class}",
                title: "{props.title}",
                "aria-label": "{props.aria_label}",
                "aria-haspopup": "listbox",
                "aria-expanded": open().to_string(),
                disabled,
                onclick: move |_| {
                    if disabled {
                        return;
                    }
                    if open() {
                        open.set(false);
                        return;
                    }
                    open.set(true);
                    measured.set(false);
                    let measure_id = measure_id.clone();
                    spawn(async move {
                        let script = format!(
                            "const el = document.getElementById('{measure_id}');
                            if (!el) return false;
                            const rect = el.getBoundingClientRect();
                            const below = window.innerHeight - rect.bottom - 8;
                            const above = rect.top - 8;
                            return below < {estimated_menu_height} && above > below;"
                        );
                        let fits_up = document::eval(&script)
                            .join::<bool>()
                            .await
                            .unwrap_or(false);
                        drop_up.set(fits_up);
                        measured.set(true);
                    });
                },
                onkeydown: move |event| {
                    if event.key() == Key::Escape {
                        open.set(false);
                    }
                },
                span { class: "app-select-label", "{current_label}" }
                if let Some(trailing) = current_trailing {
                    span { class: "app-select-trailing", "{trailing}" }
                }
                i { class: "fa-solid fa-chevron-down app-select-caret" }
            }
            if open() {
                div {
                    class: "app-select-backdrop",
                    onclick: move |_| open.set(false),
                }
                div { class: "{menu_class}", role: "listbox",
                    for option in props.options.iter() {
                        {
                            let option_value = option.value.clone();
                            let label = option.label.clone();
                            let trailing = option.trailing.clone();
                            let selected = option.value == value;
                            let option_class = if selected {
                                "app-select-option selected"
                            } else {
                                "app-select-option"
                            };
                            rsx! {
                                button {
                                    r#type: "button",
                                    class: "{option_class}",
                                    role: "option",
                                    "aria-selected": selected.to_string(),
                                    onclick: move |_| {
                                        open.set(false);
                                        onchange.call(option_value.clone());
                                    },
                                    span { class: "app-select-option-label", "{label}" }
                                    if selected {
                                        i { class: "fa-solid fa-check app-select-check" }
                                    }
                                    if let Some(trailing) = trailing {
                                        span { class: "app-select-option-trailing", "{trailing}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
