use std::{path::Path, sync::Arc};

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::{
    components::select::{Select, SelectOption},
    components::signal_ext::SignalWriteExt,
    i18n::I18n,
    services::{
        app_log::{AppLog, LogLevel},
        core_manager::{
            available_releases, core_storage_directory, default_release, install_release,
            remove_install, with_default_release, Channel, Engine,
        },
        database::{database_path, CoreInstall, Database},
        geo_assets::{
            engine_label, geo_asset_directory, geo_asset_status, update_geo_assets, GeoAssetStatus,
        },
        proxy_core::ProxyCoreService,
        subscription_manager::{engine_understands, refresh_subscription},
    },
};

#[component]
pub(super) fn CoreManagement() -> Element {
    let database = use_context::<Arc<Database>>();
    let mut data_revision = use_context::<Signal<u64>>();
    let i18n = use_context::<I18n>();
    let _revision = data_revision();
    let mut engine = use_signal(|| "xray".to_string());
    let mut channel = use_signal(|| "main".to_string());
    let mut selected_version = use_signal(String::new);
    let initial_releases = with_default_release(
        Engine::Xray,
        Channel::Main,
        database
            .cached_core_releases("xray", "main")
            .unwrap_or_default(),
    );
    let mut releases = use_signal(|| initial_releases);
    let mut release_busy = use_signal(|| false);
    let mut status = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut download_progress = use_signal(|| None::<(u64, Option<u64>)>);
    let mut geo_busy = use_signal(|| Option::<Engine>::None);
    let mut geo_status = use_signal(String::new);
    let installed = database.core_installs().unwrap_or_default();
    let xray_geo_status = geo_asset_status(Engine::Xray);
    let sing_box_geo_status = geo_asset_status(Engine::SingBox);
    let mihomo_geo_status = geo_asset_status(Engine::Mihomo);

    let current_engine = engine_from_id(&engine());
    let current_channel = if channel() == "preview" {
        Channel::Preview
    } else {
        Channel::Main
    };
    let default_version =
        default_release(current_engine, current_channel).map(|release| release.version);
    let release_list = releases();
    let selected_release = release_list
        .iter()
        .find(|release| release.version == selected_version())
        .or_else(|| release_list.first())
        .cloned();
    let has_selected_release = selected_release.is_some();
    let release_for_download = selected_release.clone();
    let download_database = Arc::clone(&database);
    let refresh_database = Arc::clone(&database);
    let engine_cache_database = Arc::clone(&database);
    let channel_cache_database = Arc::clone(&database);
    let on_download = move |_| {
        if busy() {
            return;
        }
        let Some(release) = release_for_download.clone() else {
            status.set_if_alive(
                i18n.t("Select an available release version first.")
                    .to_string(),
            );
            return;
        };
        let selected_engine = engine_from_id(&engine());
        let selected_channel = if channel() == "preview" {
            Channel::Preview
        } else {
            Channel::Main
        };
        busy.set_if_alive(true);
        download_progress.set_if_alive(Some((0, None)));
        status.set_if_alive(format!("{} {}...", i18n.t("Downloading"), release.version));
        let database = Arc::clone(&download_database);
        let mut download_progress = download_progress;
        spawn(async move {
            match install_release(
                &database,
                selected_engine,
                selected_channel,
                &release,
                move |received, total| download_progress.set_if_alive(Some((received, total))),
            )
            .await
            {
                Ok(install) => {
                    status.set_if_alive(format!(
                        "{} {} {} ({})",
                        i18n.t("Installed"),
                        install.engine,
                        install.channel,
                        install.version
                    ));
                    data_revision.with_mut(|revision| *revision += 1);
                }
                Err(error) => status.set_if_alive(format!("Download failed: {error}")),
            }
            download_progress.set_if_alive(None);
            busy.set_if_alive(false);
        });
    };
    let on_refresh_releases = move |_| {
        if release_busy() {
            return;
        }
        release_busy.set_if_alive(true);
        status.set_if_alive(i18n.t("Refreshing available versions...").to_string());
        let database = Arc::clone(&refresh_database);
        let engine_id = engine();
        let channel_id = channel();
        let selected_engine = engine_from_id(&engine_id);
        let selected_channel = if channel_id == "preview" {
            Channel::Preview
        } else {
            Channel::Main
        };
        spawn(async move {
            match available_releases(selected_engine, selected_channel).await {
                Ok(found) => {
                    match database.replace_core_release_cache(&engine_id, &channel_id, &found) {
                        Ok(()) => {
                            selected_version.set_if_alive(String::new());
                            releases.set_if_alive(found.clone());
                            status.set_if_alive(format!(
                                "{} {} {}",
                                i18n.t("Loaded"),
                                found.len(),
                                i18n.t("available versions.")
                            ));
                        }
                        Err(error) => {
                            status.set_if_alive(format!("Could not save release versions: {error}"))
                        }
                    }
                }
                Err(error) => status.set_if_alive(format!("Could not load releases: {error}")),
            }
            release_busy.set_if_alive(false);
        });
    };
    let update_geo = EventHandler::new(move |target: Engine| {
        if geo_busy().is_some() {
            return;
        }
        geo_busy.set_if_alive(Some(target));
        geo_status.set_if_alive(format!(
            "{} {} {}",
            i18n.t("Updating"),
            engine_label(target),
            i18n.t("geodata...")
        ));
        spawn(async move {
            match update_geo_assets(target).await {
                Ok(()) => {
                    geo_status.set_if_alive(format!(
                        "{} {}",
                        engine_label(target),
                        i18n.t("geodata updated.")
                    ));
                    data_revision.with_mut(|revision| *revision += 1);
                }
                Err(error) => geo_status.set_if_alive(format!("Geodata update failed: {error}")),
            }
            geo_busy.set_if_alive(None);
        });
    });

    let use_core_hint = i18n.t(
        "\"Use this core\" switches the active engine; the next started subscription runs on it. Deleting an installation removes its binary from disk but keeps your subscriptions and settings.",
    );
    let current_download_progress = download_progress();
    let download_progress_display = current_download_progress.and_then(|(received, total)| {
        total.filter(|total| *total > 0).map(|total| {
            let percent = received.saturating_mul(100).saturating_div(total).min(100);
            (received, total, percent)
        })
    });

    rsx! {
        section { class: "card settings-card core-management-card",
            h3 {
                i { class: "fa-solid fa-microchip" }
                "{i18n.t(\"Core Management\")}"
            }
            p { class: "settings-hint",
                i { class: "fa-solid fa-circle-info" }
                "{i18n.t(\"Cloak DX runs on an external proxy engine. Download Xray-core, sing-box or mihomo here, choose which installed build to use, and keep the geodata its routing rules depend on up to date. The selected core is what the sidebar shows and what every subscription starts.\")}"
            }
            div { class: "setting-divider", "{i18n.t(\"Download Core\")}" }
            p { class: "settings-hint",
                i { class: "fa-solid fa-circle-info" }
                "{i18n.t(\"Pick a core, release channel, and version, then download it. Versions are listed from the official release pages for this system's architecture; the built-in default is always kept first as a rollback version. Refresh the list after switching core or channel.\")}"
            }
            div { class: "setting-item storage-path-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Proxy core storage\")}" }
                    span { "{i18n.t(\"Downloaded core binaries\")}" }
                }
                div { class: "storage-path-line",
                    code { class: "storage-path", "{core_storage_directory().display()}" }
                    button {
                        class: "btn-icon storage-path-open",
                        r#type: "button",
                        title: "{i18n.t(\"Open folder\")}",
                        "aria-label": "{i18n.t(\"Open folder\")}",
                        onclick: move |_| {
                            let _ = open_path_in_file_manager(&core_storage_directory());
                        },
                        i { class: "fa-solid fa-folder-open" }
                    }
                }
            }
            div { class: "setting-item storage-path-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"SQLite database\")}" }
                    span { "{i18n.t(\"Subscriptions and application data\")}" }
                }
                div { class: "storage-path-line",
                    code { class: "storage-path", "{database_path().display()}" }
                    button {
                        class: "btn-icon storage-path-open",
                        r#type: "button",
                        title: "{i18n.t(\"Open folder\")}",
                        "aria-label": "{i18n.t(\"Open folder\")}",
                        onclick: move |_| {
                            let _ = open_path_in_file_manager(&database_path());
                        },
                        i { class: "fa-solid fa-folder-open" }
                    }
                }
            }
            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Core\")}" }
                    span { "{i18n.t(\"Select which core release to install\")}" }
                }
                Select {
                    class: "setting-select",
                    value: engine(),
                    options: vec![
                        SelectOption::new("xray", "Xray-core"),
                        SelectOption::new("sing-box", "sing-box"),
                        SelectOption::new("mihomo", "mihomo"),
                    ],
                    onchange: move |value: String| {
                        engine.set(value.clone());
                        selected_version.set_if_alive(String::new());
                        let engine_id = value;
                        let selected_engine = engine_from_id(&engine_id);
                        let channel_id = if channel() == "preview" { "preview" } else { "main" };
                        let selected_channel = if channel_id == "preview" {
                            Channel::Preview
                        } else {
                            Channel::Main
                        };
                        releases.set_if_alive(with_default_release(
                            selected_engine,
                            selected_channel,
                            engine_cache_database
                                .cached_core_releases(&engine_id, channel_id)
                                .unwrap_or_default(),
                        ));
                    },
                }
            }
            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Release channel\")}" }
                    span { "{i18n.t(\"Main is stable; preview tracks prereleases\")}" }
                }
                Select {
                    class: "setting-select",
                    value: channel(),
                    options: vec![
                        SelectOption::new("main", i18n.t("Main (stable)")),
                        SelectOption::new("preview", "Preview"),
                    ],
                    onchange: move |value: String| {
                        channel.set(value.clone());
                        selected_version.set_if_alive(String::new());
                        let engine_id = engine();
                        let selected_engine = engine_from_id(&engine_id);
                        let channel_id = if value == "preview" { "preview" } else { "main" };
                        let selected_channel = if channel_id == "preview" {
                            Channel::Preview
                        } else {
                            Channel::Main
                        };
                        releases.set_if_alive(with_default_release(
                            selected_engine,
                            selected_channel,
                            channel_cache_database
                                .cached_core_releases(&engine_id, channel_id)
                                .unwrap_or_default(),
                        ));
                    },
                }
            }
            div { class: "setting-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Available version\")}" }
                    span { "{i18n.t(\"Releases matching this core, channel, and system architecture\")}" }
                }
                button {
                    class: "btn-icon",
                    title: i18n.t("Refresh available versions"),
                    "aria-label": i18n.t("Refresh available versions"),
                    disabled: release_busy(),
                    onclick: on_refresh_releases,
                    if release_busy() {
                        i { class: "fa-solid fa-rotate fa-spin" }
                    } else {
                        i { class: "fa-solid fa-rotate" }
                    }
                }
                if !release_list.is_empty() {
                    Select {
                        class: "setting-select",
                        value: if selected_version().is_empty() {
                            release_list[0].version.clone()
                        } else {
                            selected_version()
                        },
                        options: release_list
                            .iter()
                            .map(|release| {
                                let label = if default_version.as_deref()
                                    == Some(release.version.as_str())
                                {
                                    format!(
                                        "{} · {}",
                                        release.version,
                                        i18n.t("Built-in default")
                                    )
                                } else {
                                    format!("{} · {}", release.version, release.published_at)
                                };
                                SelectOption::new(release.version.clone(), label)
                            })
                            .collect::<Vec<_>>(),
                        onchange: move |value: String| selected_version.set_if_alive(value),
                    }
                } else if release_busy() {
                    span { class: "core-status-message", "{i18n.t(\"Refreshing versions...\")}" }
                } else {
                    span { class: "core-status-message",
                        "{i18n.t(\"No cached versions. Click refresh to load releases.\")}"
                    }
                }
            }
            button {
                class: "btn-primary core-download-button",
                disabled: busy() || !has_selected_release,
                onclick: on_download,
                if busy() {
                    i { class: "fa-solid fa-spinner fa-spin" }
                    "{i18n.t(\"Downloading...\")}"
                } else {
                    i { class: "fa-solid fa-download" }
                    "{i18n.t(\"Download and Install\")}"
                }
            }
            if busy() {
                if let Some((received, _total)) = current_download_progress {
                    div { class: "core-download-progress",
                        if let Some((received, total, percent)) = download_progress_display {
                            progress {
                                class: "core-download-progress-bar",
                                max: "100",
                                value: "{percent}",
                                "aria-label": i18n.t("Download progress"),
                            }
                            span { "{percent}% · {format_bytes(received)} / {format_bytes(total)}" }
                        } else {
                            progress {
                                class: "core-download-progress-bar",
                                max: "100",
                                "aria-label": i18n.t("Download progress"),
                            }
                            span { "{format_bytes(received)}" }
                        }
                    }
                }
            }
            if !status().is_empty() {
                p { class: "core-status-message", role: "status", "{status}" }
            }

            div { class: "setting-divider", "{i18n.t(\"Installed Cores\")}" }
            p { class: "settings-hint",
                i { class: "fa-solid fa-circle-info" }
                "{use_core_hint}"
            }
            if installed.is_empty() {
                div { class: "empty-state", "{i18n.t(\"No cores installed yet.\")}" }
            } else {
                div { class: "core-install-list",
                    for install in installed {
                        CoreInstallRow {
                            key: "{install.engine}-{install.channel}-{install.version}",
                            install,
                        }
                    }
                }
            }

            div { class: "setting-divider", "{i18n.t(\"Geo Assets\")}" }
            p { class: "settings-hint",
                i { class: "fa-solid fa-circle-info" }
                "{i18n.t(\"Bypass mainland China, ad blocking, and local DNS rules match traffic through these GeoIP/GeoSite files. Download or update them once per engine; a running core keeps the data it loaded at startup, so restart it to pick up new files.\")}"
            }
            div { class: "setting-item storage-path-item",
                div { class: "setting-info",
                    label { "{i18n.t(\"Asset directory\")}" }
                    span { "{i18n.t(\"All GeoIP and GeoSite data files share this folder\")}" }
                }
                code { class: "storage-path", "{geo_asset_directory().display()}" }
            }
            div { class: "core-install-list",
                GeoAssetRow {
                    engine: Engine::Xray,
                    title: i18n.t("Xray-core geodata").to_string(),
                    summary: geo_asset_summary(&xray_geo_status, i18n),
                    installed: xray_geo_status.iter().all(|status| status.size.is_some()),
                    busy: geo_busy() == Some(Engine::Xray),
                    on_update: update_geo,
                }
                GeoAssetRow {
                    engine: Engine::SingBox,
                    title: i18n.t("sing-box geodata").to_string(),
                    summary: geo_asset_summary(&sing_box_geo_status, i18n),
                    installed: sing_box_geo_status.iter().all(|status| status.size.is_some()),
                    busy: geo_busy() == Some(Engine::SingBox),
                    on_update: update_geo,
                }
                GeoAssetRow {
                    engine: Engine::Mihomo,
                    title: i18n.t("mihomo geodata").to_string(),
                    summary: geo_asset_summary(&mihomo_geo_status, i18n),
                    installed: mihomo_geo_status.iter().all(|status| status.size.is_some()),
                    busy: geo_busy() == Some(Engine::Mihomo),
                    on_update: update_geo,
                }
            }
            if !geo_status().is_empty() {
                p { class: "core-status-message", role: "status", "{geo_status}" }
            }
        }
    }
}

#[component]
fn GeoAssetRow(
    engine: Engine,
    title: String,
    summary: String,
    installed: bool,
    busy: bool,
    on_update: EventHandler<Engine>,
) -> Element {
    let i18n = use_context::<I18n>();

    rsx! {
        div { class: "core-install-row",
            div { class: "core-install-info",
                strong { "{title}" }
                span { "{summary}" }
            }
            div { class: "core-install-actions",
                button {
                    class: "btn-secondary small",
                    title: i18n.t("Download the latest official geodata files"),
                    disabled: busy,
                    onclick: move |_| on_update.call(engine),
                    if busy {
                        i { class: "fa-solid fa-spinner fa-spin" }
                        if installed {
                            "{i18n.t(\"Updating...\")}"
                        } else {
                            "{i18n.t(\"Downloading...\")}"
                        }
                    } else {
                        i { class: "fa-solid fa-rotate" }
                        if installed {
                            "{i18n.t(\"Update\")}"
                        } else {
                            "{i18n.t(\"Download\")}"
                        }
                    }
                }
            }
        }
    }
}

fn engine_from_id(value: &str) -> Engine {
    match value {
        "xray" => Engine::Xray,
        "mihomo" => Engine::Mihomo,
        _ => Engine::SingBox,
    }
}

fn geo_asset_summary(statuses: &[GeoAssetStatus], i18n: I18n) -> String {
    statuses
        .iter()
        .map(|status| match status.size {
            Some(size) => format!("{} ({})", status.file_name, format_bytes(size)),
            None => format!("{} ({})", status.file_name, i18n.t("not downloaded")),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut amount = bytes as f64;
    let mut unit = 0;
    while amount >= 1024.0 && unit < UNITS.len() - 1 {
        amount /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{amount:.1} {}", UNITS[unit])
    }
}

/// Opens a directory, or the directory containing a file, in the desktop file
/// manager.
fn open_path_in_file_manager(path: &Path) -> Result<(), String> {
    let directory = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.to_path_buf())
    };
    if !directory.exists() {
        let _ = std::fs::create_dir_all(&directory);
    }

    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";

    std::process::Command::new(program)
        .arg(&directory)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {}: {error}", directory.display()))
}

#[component]
fn CoreInstallRow(install: CoreInstall) -> Element {
    let database = use_context::<Arc<Database>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let mut data_revision = use_context::<Signal<u64>>();
    let i18n = use_context::<I18n>();
    let app_log = use_context::<AppLog>();
    let database_for_click = Arc::clone(&database);
    let proxy_core_for_click = Arc::clone(&proxy_core);
    let database_for_delete = Arc::clone(&database);
    let install_for_delete = install.clone();
    let engine = install.engine.clone();
    let channel = install.channel.clone();
    let version = install.version.clone();
    let mut delete_busy = use_signal(|| false);
    let mut switch_busy = use_signal(|| false);
    let mut delete_error = use_signal(String::new);

    rsx! {
        div { class: "core-install-row",
            div { class: "core-install-info",
                strong { "{install.engine} · {install.version}" }
                span { "{install.channel} · {install.executable_path}" }
            }
            div { class: "core-install-actions",
                if install.selected {
                    span { class: "status-badge connected", "{i18n.t(\"Selected\")}" }
                } else {
                    button {
                        class: "btn-secondary small",
                        disabled: switch_busy(),
                        onclick: move |_| {
                            if switch_busy() {
                                return;
                            }
                            switch_busy.set_if_alive(true);
                            delete_error.set_if_alive(String::new());
                            let database = Arc::clone(&database_for_click);
                            let proxy_core = Arc::clone(&proxy_core_for_click);
                            let engine = engine.clone();
                            let channel = channel.clone();
                            let version = version.clone();
                            spawn_forever(async move {
                                let was_running = proxy_core.status().running;
                                // `select_core` checks and grants the new
                                // binary's TUN capabilities before stopping
                                // the running core, then persists the switch.
                                let select_core = Arc::clone(&proxy_core);
                                let select_database = Arc::clone(&database);
                                let select_engine = engine.clone();
                                let select_channel = channel.clone();
                                let select_version = version.clone();
                                let selected = tokio::task::spawn_blocking(move || {
                                    select_core.select_core(
                                        &select_database,
                                        &select_engine,
                                        &select_channel,
                                        &select_version,
                                    )
                                })
                                .await;
                                match selected {
                                    Ok(Ok(())) => {
                                        data_revision.with_mut(|revision| *revision += 1);
                                        // The stored payload was fetched for
                                        // the previously selected core. Xray
                                        // cannot run sing-box JSON or Clash
                                        // YAML, so ask the provider for a list
                                        // it can read before the new core
                                        // starts.
                                        if let Some(subscription) = database
                                            .selected_subscription()
                                            .ok()
                                            .flatten()
                                        {
                                            if !engine_understands(&engine, &subscription.raw_config) {
                                                let socks_port =
                                                    proxy_core.status().socks_port;
                                                match refresh_subscription(
                                                    &database,
                                                    &subscription,
                                                    socks_port,
                                                    &engine,
                                                )
                                                .await
                                                {
                                                    Ok(()) => data_revision
                                                        .with_mut(|revision| *revision += 1),
                                                    Err(message) => {
                                                        app_log.record(
                                                            LogLevel::Error,
                                                            "Subscriptions",
                                                            format!(
                                                                "Could not fetch a {} payload for {}: {message}",
                                                                engine,
                                                                subscription.name,
                                                            ),
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                        if was_running {
                                            let restart_core = Arc::clone(&proxy_core);
                                            let restart_database = Arc::clone(&database);
                                            let restarted = tokio::task::spawn_blocking(move || {
                                                restart_core
                                                    .start_selected_subscription(&restart_database)
                                            })
                                            .await;
                                            let failure = match restarted {
                                                Ok(Ok(_)) => None,
                                                Ok(Err(message)) => Some(message),
                                                Err(error) => Some(error.to_string()),
                                            };
                                            if let Some(message) = failure {
                                                delete_error.set_if_alive(message.clone());
                                                app_log.record(
                                                    LogLevel::Error,
                                                    "Proxy core",
                                                    format!(
                                                        "Failed to start {engine}: {message}",
                                                    ),
                                                );
                                            }
                                        }
                                    }
                                    Ok(Err(error)) => delete_error.set_if_alive(error),
                                    Err(error) => delete_error.set_if_alive(error.to_string()),
                                }
                                switch_busy.set_if_alive(false);
                            });
                        },
                        if switch_busy() {
                            i { class: "fa-solid fa-spinner fa-spin" }
                        }
                        "{i18n.t(\"Use this core\")}"
                    }
                }
                button {
                    class: "btn-icon",
                    title: i18n.t("Delete core"),
                    "aria-label": i18n.t("Delete core"),
                    disabled: delete_busy(),
                    onclick: move |_| {
                        if delete_busy() {
                            return;
                        }
                        delete_busy.set_if_alive(true);
                        delete_error.set_if_alive(String::new());
                        let database = Arc::clone(&database_for_delete);
                        let install = install_for_delete.clone();
                        // Deleting removes the install directory recursively;
                        // keep that off the UI thread.
                        spawn_forever(async move {
                            let outcome = tokio::task::spawn_blocking(move || {
                                remove_install(&database, &install)
                            })
                            .await;
                            match outcome {
                                Ok(Ok(())) => data_revision.with_mut(|revision| *revision += 1),
                                Ok(Err(error)) => delete_error.set_if_alive(error),
                                Err(error) => delete_error.set_if_alive(error.to_string()),
                            }
                            delete_busy.set_if_alive(false);
                        });
                    },
                    if delete_busy() {
                        i { class: "fa-solid fa-spinner fa-spin" }
                    } else {
                        i { class: "fa-solid fa-trash" }
                    }
                }
            }
            if !delete_error().is_empty() {
                p { class: "core-status-message error", role: "alert", "{delete_error}" }
            }
        }
    }
}
