use std::sync::Arc;

use dioxus::prelude::*;

use crate::{
    components::select::{Select, SelectOption},
    i18n::{I18n, Language},
    services::{
        database::Database,
        failover::{
            primary_check_interval_seconds, set_primary_check_interval_seconds,
            MAX_PRIMARY_CHECK_INTERVAL_SECONDS, MIN_PRIMARY_CHECK_INTERVAL_SECONDS,
        },
        proxy_test::{set_test_concurrency, test_concurrency, MAX_TEST_CONCURRENCY},
        subscription_manager::{updates_via_proxy, UPDATE_VIA_PROXY_SETTING},
    },
    theme::Theme,
};

/// Preferences card shown at the top of Settings → General.
///
/// Theme and language used to be rendered as large option lists; both are
/// single-choice values, so they live in compact selects next to the update
/// preference instead of filling half the page. Every change is applied to the
/// app-level signals immediately, which also persists it to SQLite.
#[component]
pub(super) fn PreferencesSettings() -> Element {
    let mut theme = use_context::<Signal<Theme>>();
    let mut i18n = use_context::<I18n>();
    let database = use_context::<Arc<Database>>();
    let mut tuning_open = use_signal(|| false);
    let mut update_via_proxy = use_signal(|| updates_via_proxy(&database));
    let save_database = Arc::clone(&database);
    // How often the background monitor checks the active group's primary.
    // Saved immediately like the other preferences.
    let mut primary_interval = use_signal(|| primary_check_interval_seconds(&database));
    let mut primary_interval_revision = use_signal(|| 0_u64);
    let _ = primary_interval_revision();
    let interval_database = Arc::clone(&database);
    let on_primary_interval = move |event: FormEvent| {
        let Ok(seconds) = event.value().trim().parse::<u64>() else {
            // Re-render so the field shows the stored value again.
            primary_interval_revision.with_mut(|revision| *revision += 1);
            return;
        };
        let seconds = seconds.clamp(
            MIN_PRIMARY_CHECK_INTERVAL_SECONDS,
            MAX_PRIMARY_CHECK_INTERVAL_SECONDS,
        );
        if set_primary_check_interval_seconds(&interval_database, seconds).is_ok() {
            primary_interval.set(seconds);
        }
        primary_interval_revision.with_mut(|revision| *revision += 1);
    };

    // Node tests run one temporary core per node, so this shared limit bounds
    // how many Xray or sing-box tests run at once.
    let mut concurrency = use_signal(|| test_concurrency(&database));
    let mut concurrency_revision = use_signal(|| 0_u64);
    let _ = concurrency_revision();
    let concurrency_database = Arc::clone(&database);
    let on_concurrency = move |event: FormEvent| {
        let Ok(value) = event.value().trim().parse::<u16>() else {
            // Re-render so the field shows the stored value again.
            concurrency_revision.with_mut(|revision| *revision += 1);
            return;
        };
        let value = value.clamp(1, MAX_TEST_CONCURRENCY);
        if set_test_concurrency(&concurrency_database, value).is_ok() {
            concurrency.set(value);
        }
        concurrency_revision.with_mut(|revision| *revision += 1);
    };

    rsx! {
        section { class: "card settings-card",
            h3 {
                i { class: "fa-solid fa-sliders" }
                "{i18n.t(\"Preferences\")}"
            }
            p { class: "settings-hint",
                i { class: "fa-solid fa-circle-info" }
                "{i18n.t(\"Changes apply immediately and are restored on the next launch.\")}"
            }

            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Theme\")}" }
                    span { "{i18n.t(\"Colour scheme for the app window\")}" }
                }
                Select {
                    class: "setting-select theme-select",
                    value: theme().key().to_string(),
                    options: Theme::ALL
                        .iter()
                        .map(|theme_option| {
                            SelectOption::new(theme_option.key(), i18n.t(theme_option.label()))
                        })
                        .collect::<Vec<_>>(),
                    onchange: move |value: String| theme.set(Theme::from_key(&value)),
                }
            }
            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Language\")}" }
                    span { "{i18n.t(\"Language of the interface\")}" }
                }
                Select {
                    class: "setting-select",
                    value: i18n.language().key().to_string(),
                    options: Language::ALL
                        .iter()
                        .map(|language| SelectOption::new(language.key(), language.label()))
                        .collect::<Vec<_>>(),
                    onchange: move |value: String| i18n.set_language(Language::from_key(&value)),
                }
            }

            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Update through the proxy\")}" }
                    span { "{i18n.t(\"Download through the running core so a blocked subscription URL stays reachable. While the core is stopped, updates go out directly.\")}" }
                }
                label { class: "toggle-switch small",
                    input {
                        r#type: "checkbox",
                        id: "update-via-proxy-toggle",
                        checked: update_via_proxy(),
                        onchange: move |event| {
                            let enabled = event.checked();
                            update_via_proxy.set(enabled);
                            let _ = save_database.set_setting(
                                UPDATE_VIA_PROXY_SETTING,
                                if enabled { "1" } else { "0" },
                            );
                        },
                    }
                    span { class: "slider" }
                }
            }

            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Primary check interval\")}" }
                    span {
                        "{i18n.t(\"How often the primary node of the active failover group is checked. A failed check is confirmed right away, and if the node is down the best node in the same group replaces it automatically.\")}"
                    }
                }
                label {
                    class: "setting-number",
                    title: i18n.t("Primary check interval"),
                    input {
                        class: "form-input",
                        r#type: "number",
                        min: "{MIN_PRIMARY_CHECK_INTERVAL_SECONDS}",
                        max: "{MAX_PRIMARY_CHECK_INTERVAL_SECONDS}",
                        value: "{primary_interval()}",
                        "aria-label": i18n.t("Primary check interval"),
                        onchange: on_primary_interval,
                    }
                    span { "{i18n.t(\"sec\")}" }
                }
            }

            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Test concurrency\")}" }
                    span { "{i18n.t(\"How many nodes are tested at once (1-30). Each tested node runs its own temporary core.\")}" }
                }
                input {
                    class: "setting-input",
                    r#type: "number",
                    min: "1",
                    max: "{MAX_TEST_CONCURRENCY}",
                    value: "{concurrency()}",
                    onchange: on_concurrency,
                }
            }

            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Network tuning guide\")}" }
                    span { "{i18n.t(\"View Debian kernel commands for enabling BBR and checking congestion control.\")}" }
                }
                button {
                    class: "btn-secondary small",
                    id: "open-network-tuning-btn",
                    onclick: move |_| tuning_open.set(true),
                    i { class: "fa-solid fa-book-open" }
                    "{i18n.t(\"Show configuration\")}"
                }
            }
        }

        if tuning_open() {
                div {
                    class: "modal-overlay active",
                    id: "network-tuning-modal",
                    role: "dialog",
                    "aria-modal": "true",
                    div { class: "modal",
                        div { class: "modal-header",
                            h3 { "{i18n.t(\"Network tuning guide\")}" }
                            button {
                                class: "modal-close",
                                id: "close-network-tuning-modal-btn",
                                "aria-label": "{i18n.t(\"Close dialog\")}",
                                onclick: move |_| tuning_open.set(false),
                                i { class: "fa-solid fa-xmark" }
                            }
                        }
                        div { class: "modal-body",
                            p { class: "settings-hint",
                                "{i18n.t(\"Run these commands in a terminal, then restart the proxy core so new connections use BBR.\")}"
                            }
                            div { class: "form-group",
                                label { class: "form-label", "{i18n.t(\"Enabling BBR on Debian\")}" }
                                pre { class: "tuning-command",
                                    code {
                                        "sudo modprobe tcp_bbr\n\
                                         echo tcp_bbr | sudo tee /etc/modules-load.d/tcp_bbr.conf\n\
                                         printf 'net.core.default_qdisc=fq\\nnet.ipv4.tcp_congestion_control=bbr\\n' | sudo tee /etc/sysctl.d/99-bbr.conf\n\
                                         sudo sysctl --system"
                                    }
                                }
                            }
                            div { class: "form-group",
                                label { class: "form-label", "{i18n.t(\"Verify the result\")}" }
                                pre { class: "tuning-command",
                                    code {
                                        "cat /proc/sys/net/ipv4/tcp_available_congestion_control\n\
                                         cat /proc/sys/net/ipv4/tcp_congestion_control\n\
                                         sysctl net.core.default_qdisc"
                                    }
                                }
                            }
                            p { class: "settings-hint",
                                "{i18n.t(\"Xray · General → TCP congestion should stay set to bbr (with TCP Fast Open enabled). BBR is a Linux kernel setting, so sing-box and mihomo benefit from it automatically after enabling it system-wide.\")}"
                            }
                        }
                        div { class: "modal-footer",
                            button {
                                class: "btn-primary",
                                id: "close-network-tuning-footer-btn",
                                onclick: move |_| tuning_open.set(false),
                                "{i18n.t(\"Close\")}"
                            }
                        }
                    }
                }
            }
    }
}
