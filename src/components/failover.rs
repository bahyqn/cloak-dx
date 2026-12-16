//! Configure the failover groups of the selected subscription.
//!
//! Each group is a named, ordered chain of node keys stored in SQLite. The
//! first entry is the primary node and the rest are backups; the background
//! monitor in [`crate::services::failover`] follows the group marked active
//! and moves the running core along it when the connection stops working.
//! Editing happens here and is saved immediately.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::components::{
    network::{
        check_dns, check_google, check_ippure, check_services, NetworkTestUi, NodeProbe,
        NodeResultPersistence, ProbeTarget,
    },
    proxies::{start_test_run_with_i18n, ProxyTestUi, TestKind},
    select::{Select, SelectOption},
};
use crate::i18n::I18n;
use crate::services::{
    app_log::{AppLog, LogLevel},
    country::{country_flag, country_name},
    database::{Database, FailoverGroup, Subscription},
    failover::{
        selected_test, set_selected_test, set_test_interval_minutes, test_interval_minutes,
        NodeCheck, MAX_TEST_INTERVAL_MINUTES,
    },
    network_test::DnsLeakVerdict,
    proxy_core::ProxyCoreService,
    proxy_test::GoogleExitResult,
    subscription_manager::{
        filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key, SubscriptionNode,
    },
    test_results::{NetworkCheck, NodeNetworkResults, SharedTestResults},
};

/// One row of the configured chain, with the handlers its buttons call.
struct ChainRowData {
    key: String,
    number: usize,
    label: String,
    name: String,
    detail: String,
    primary: bool,
    missing: bool,
    locked: bool,
    can_move_up: bool,
    can_move_down: bool,
    on_move_up: EventHandler<()>,
    on_move_down: EventHandler<()>,
    on_set_primary: EventHandler<()>,
    on_remove: EventHandler<()>,
    probes: Vec<ProbeBadge>,
}

/// The rules shown in the Auto Failover help dialog.
const FAILOVER_RULES: [&str; 5] = [
    "If the node selected on Proxy Nodes is not part of any failover group, Auto Failover turns off automatically.",
    "Every group has a Test button that runs the same checks as the Network page's Test (latency, Google exit, IPPure, DNS leak and Service Access) on every node of the group.",
    "Activating a group switches the connection to that group's primary node (its first node); the previous node is not added to the group. The other nodes are backups used to find a replacement.",
    "A primary whose latency, Google exit, Google ping, IPPure location and human ratio, and DNS leak are all normal is never replaced.",
    "Only a backup whose checks are all normal can replace an unhealthy primary; a backup with latency or Google exit problems is excluded. The best eligible backup (lowest latency, then lowest Google ping, then highest human ratio) is used.",
];

/// One row in the multi-select check menu.
struct CheckRowData {
    key: &'static str,
    label: &'static str,
    checked: bool,
    on_toggle: EventHandler<bool>,
}

/// One group tab; its test button works without activating the group.
struct GroupTabData {
    id: i64,
    name: String,
    active: bool,
    on_test: EventHandler<()>,
}

/// Compact connectivity result shown to the right of a node name.
struct ProbeBadge {
    class: String,
    text: String,
    title: String,
}

/// Snapshot of the shared per-node results used to render a chain row.
struct ChainResults<'a> {
    network: &'a HashMap<String, NodeNetworkResults>,
    running: &'a HashMap<String, HashSet<NetworkCheck>>,
    latencies: &'a HashMap<String, String>,
    exits: &'a HashMap<String, GoogleExitResult>,
}

#[component]
pub fn FailoverPage() -> Element {
    let database = use_context::<Arc<Database>>();
    let data_revision = use_context::<Signal<u64>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let i18n = use_context::<I18n>();
    let app_log = use_context::<AppLog>();
    let network_ui = use_context::<NetworkTestUi>();
    let _revision = data_revision();
    let mut picked = use_signal(String::new);
    let mut selected_group = use_signal(|| 0_i64);
    let mut checks_open = use_signal(|| false);
    let mut show_rules = use_signal(|| false);
    let testing_group = use_signal(|| None::<i64>);
    let shared = use_context::<SharedTestResults>();
    let test_ui = use_context::<ProxyTestUi>();
    // Results are shared with the Dashboard and Network page, so a test run
    // there fills these badges too.
    let network_results = (shared.network)();
    let running_results = (shared.running)();
    let latency_results = (test_ui.latencies)();
    let exit_results = (test_ui.exits)();
    let test_interval = test_interval_minutes(&database);
    let test_selection = selected_test(&database);

    let selected = database.selected_subscription().ok().flatten();
    let enabled = selected
        .as_ref()
        .is_some_and(|subscription| database.failover_enabled(subscription.id).unwrap_or(false));
    let groups = selected
        .as_ref()
        .map(|subscription| {
            database
                .failover_groups(subscription.id)
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let subscription_id = selected.as_ref().map(|subscription| subscription.id);
    let selected_group_id = selected_group();
    // Until the user picks a tab (or after a deletion), the active group is
    // the one shown and highlighted.
    let group = groups
        .iter()
        .find(|group| group.id == selected_group_id)
        .or_else(|| groups.iter().find(|group| group.active))
        .or_else(|| groups.first());
    let selected_tab_id = group.map(|group| group.id);
    let selected_node_key = selected
        .as_ref()
        .and_then(|subscription| subscription.selected_node_key.clone());
    let group_tabs = groups
        .iter()
        .map(|group| {
            let test_database = Arc::clone(&database);
            let test_core = Arc::clone(&proxy_core);
            let test_subscription = selected.clone();
            let test_group = group.clone();
            let test_shared = shared;
            let test_proxy_ui = test_ui;
            let test_network_ui = network_ui;
            let test_logs = app_log;
            let test_i18n = i18n;
            let mut busy = testing_group;
            GroupTabData {
                id: group.id,
                name: group.name.clone(),
                active: group.active,
                on_test: EventHandler::new(move |_: ()| {
                    if (busy)().is_some() {
                        return;
                    }
                    let Some(subscription) = test_subscription.clone() else {
                        return;
                    };
                    let group = test_group.clone();
                    busy.set(Some(group.id));
                    let database = Arc::clone(&test_database);
                    let proxy_core = Arc::clone(&test_core);
                    // Run exactly what the Dashboard's Test All and the Network
                    // page's Test run, for every node of the group.
                    // Root-scoped so navigating away never drops the probes
                    // mid-run and leaves their "testing" markers stuck.
                    spawn_forever(async move {
                        run_group_tests(
                            database,
                            proxy_core,
                            subscription,
                            group,
                            test_shared,
                            test_proxy_ui,
                            test_network_ui,
                            test_logs,
                            test_i18n,
                        )
                        .await;
                        busy.set(None);
                    });
                }),
            }
        })
        .collect::<Vec<_>>();
    let chain = group.map(|group| group.nodes.clone()).unwrap_or_default();

    // The chain is limited to nodes the engine that will run it can dial; the
    // same filter drives the Proxies page, so the two never disagree.
    let engine = proxy_core.active_engine(&database);
    let nodes = selected
        .as_ref()
        .map(|subscription| {
            filter_nodes_for_engine(
                Some(&engine),
                parse_subscription_nodes(&subscription.raw_config),
            )
        })
        .unwrap_or_default();
    let nodes_by_key = nodes
        .iter()
        .map(|node| (subscription_node_key(node), node.clone()))
        .collect::<HashMap<_, _>>();
    let available = nodes
        .iter()
        .filter(|node| !chain.contains(&subscription_node_key(node)))
        .cloned()
        .collect::<Vec<_>>();
    let selected_valid_len = chain
        .iter()
        .filter(|key| nodes_by_key.contains_key(*key))
        .count();
    // The badge describes the group the monitor actually follows.
    let active_valid_len = groups
        .iter()
        .find(|group| group.active)
        .map(|group| {
            group
                .nodes
                .iter()
                .filter(|key| nodes_by_key.contains_key(*key))
                .count()
        })
        .unwrap_or(0);

    // Keep the add selector on an existing node even after the chain changes.
    let picked_key = picked();
    let add_key = default_add_key(&available, &picked_key, selected_node_key.as_deref());

    let chain_rows = group
        .map(|group| {
            let results = ChainResults {
                network: &network_results,
                running: &running_results,
                latencies: &latency_results,
                exits: &exit_results,
            };
            chain_rows(
                &database,
                &proxy_core,
                app_log,
                &i18n,
                group,
                selected_node_key.as_deref(),
                subscription_id.unwrap_or_default(),
                &nodes_by_key,
                &results,
                data_revision,
            )
        })
        .unwrap_or_default();
    let add_handler = group.map(|group| {
        add_handler(
            &database,
            group.id,
            group.nodes.clone(),
            add_key.clone(),
            data_revision,
        )
    });

    // Group actions. The ids are captured so the buttons keep working while
    // the page is open; a zero id means there is nothing to act on.
    let current_group_id = group.map(|group| group.id).unwrap_or_default();
    let current_subscription_id = subscription_id.unwrap_or_default();

    let create_database = Arc::clone(&database);
    let mut create_revision = data_revision;
    let mut select_created = selected_group;
    let existing_names = groups
        .iter()
        .map(|group| group.name.clone())
        .collect::<Vec<_>>();
    let next_group_number = groups.len() + 1;
    let group_label = i18n.t("Group");
    let on_new_group = move |_| {
        let Some(subscription_id) = subscription_id else {
            return;
        };
        let mut number = next_group_number;
        let mut name = format!("{group_label} {number}");
        while existing_names.contains(&name) {
            number += 1;
            name = format!("{group_label} {number}");
        }
        if let Ok(group_id) = create_database.create_failover_group(subscription_id, &name) {
            select_created.set(group_id);
            create_revision.with_mut(|revision| *revision += 1);
        }
    };

    let rename_database = Arc::clone(&database);
    let mut rename_revision = data_revision;
    let on_rename = move |event: FormEvent| {
        if current_group_id == 0 {
            return;
        }
        let name = event.value().trim().to_string();
        if name.is_empty() {
            // Re-render so the field shows the stored name again.
            rename_revision.with_mut(|revision| *revision += 1);
            return;
        }
        if rename_database
            .rename_failover_group(current_group_id, &name)
            .is_ok()
        {
            rename_revision.with_mut(|revision| *revision += 1);
        }
    };

    let activate_database = Arc::clone(&database);
    let activate_core = Arc::clone(&proxy_core);
    let mut activate_revision = data_revision;
    let activate_chain = group.map(|group| (group.id, group.nodes.clone()));
    let on_activate = move |_: MouseEvent| {
        let Some((group_id, chain)) = activate_chain.clone() else {
            return;
        };
        if current_subscription_id == 0 {
            return;
        }
        // Rule 3: activating a group switches the connection to that group's
        // stored primary (its first node). The node used before the switch is
        // never added to the new chain.
        let primary = chain.first().cloned();
        if let Some(primary) = primary.as_deref() {
            if activate_database
                .select_subscription_node(current_subscription_id, primary)
                .is_err()
            {
                return;
            }
        }
        if activate_database
            .set_active_failover_group(current_subscription_id, group_id)
            .is_err()
        {
            return;
        }
        activate_revision.with_mut(|revision| *revision += 1);

        let Some(primary) = primary else {
            return;
        };
        // Move the running core only when it serves this subscription.
        let status = activate_core.status();
        if !status.running || status.subscription_id != Some(current_subscription_id) {
            return;
        }
        let switch_database = Arc::clone(&activate_database);
        let switch_core = Arc::clone(&activate_core);
        spawn_forever(async move {
            // A config that cannot switch live restarts the core, so keep the
            // switch off the UI thread.
            let result = tokio::task::spawn_blocking(move || {
                switch_core.switch_to_node(&switch_database, current_subscription_id, &primary)
            })
            .await;
            match result {
                Ok(Ok((_status, restarted))) => app_log.record(
                    LogLevel::Success,
                    "Failover",
                    format!(
                        "Activated a failover group and switched to its primary node{}.",
                        if restarted { " (core restarted)" } else { "" }
                    ),
                ),
                Ok(Err(message)) => app_log.record(
                    LogLevel::Error,
                    "Failover",
                    format!("Could not switch to the group's primary node: {message}"),
                ),
                Err(error) => app_log.record(
                    LogLevel::Error,
                    "Failover",
                    format!("Could not switch to the group's primary node: {error}"),
                ),
            }
        });
    };

    let delete_database = Arc::clone(&database);
    let mut delete_revision = data_revision;
    let mut select_group = selected_group;
    let on_delete = move |_: MouseEvent| {
        if current_group_id == 0 {
            return;
        }
        if delete_database
            .delete_failover_group(current_group_id)
            .is_ok()
        {
            // Fall back to the first remaining group.
            select_group.set(0);
            delete_revision.with_mut(|revision| *revision += 1);
        }
    };

    let toggle_database = Arc::clone(&database);
    let mut toggle_revision = data_revision;
    let on_toggle = move |event: FormEvent| {
        let Some(subscription_id) = subscription_id else {
            return;
        };
        if toggle_database
            .set_failover_enabled(subscription_id, event.checked())
            .is_ok()
        {
            toggle_revision.with_mut(|revision| *revision += 1);
        }
    };

    let check_rows = NodeCheck::ALL
        .into_iter()
        .map(|check| {
            let database = Arc::clone(&database);
            let mut revision = data_revision;
            CheckRowData {
                key: check.key(),
                label: check.label(),
                checked: test_selection.contains(check),
                on_toggle: EventHandler::new(move |enabled: bool| {
                    // Read the current selection at click time so quick
                    // consecutive toggles cannot overwrite each other.
                    let current = selected_test(&database);
                    if set_selected_test(&database, current.with(check, enabled)).is_ok() {
                        revision.with_mut(|revision| *revision += 1);
                    }
                }),
            }
        })
        .collect::<Vec<_>>();
    let selected_checks = test_selection.count();
    let checks_summary = if selected_checks == NodeCheck::ALL.len() {
        i18n.t("All tests").to_string()
    } else if selected_checks == 0 {
        i18n.t("No checks").to_string()
    } else {
        format!("{selected_checks} {}", i18n.t("checks"))
    };

    let interval_database = Arc::clone(&database);
    let mut interval_revision = data_revision;
    let on_interval = move |event: FormEvent| {
        let Ok(minutes) = event.value().trim().parse::<u64>() else {
            // Re-render so the field shows the stored value again.
            interval_revision.with_mut(|revision| *revision += 1);
            return;
        };
        if set_test_interval_minutes(&interval_database, minutes).is_ok() {
            interval_revision.with_mut(|revision| *revision += 1);
        }
    };

    let status = proxy_core.status();
    let running_here = selected
        .as_ref()
        .is_some_and(|subscription| status.subscription_id == Some(subscription.id));
    let has_active_group = groups.iter().any(|group| group.active);
    let (badge_class, badge_text) = if !enabled {
        ("off", i18n.t("Off"))
    } else if !has_active_group {
        ("warning", i18n.t("No active group"))
    } else if active_valid_len < 2 {
        ("warning", i18n.t("Needs nodes"))
    } else if running_here && status.running {
        ("on", i18n.t("Monitoring"))
    } else {
        ("idle", i18n.t("Waiting for core"))
    };

    rsx! {
        div { id: "failover-view", class: "view-section active failover-page",
            div { class: "view-header failover-header",
                div { class: "failover-header-text",
                    h2 { class: "page-title", "{i18n.t(\"Failover\")}" }
                    p { class: "failover-subtitle",
                        "{i18n.t(\"Keep this connection alive by moving to a backup node when the current one stops answering.\")}"
                    }
                }
                div { class: "failover-switch-group",
                    label {
                        class: if selected.is_some() { "toggle-switch failover-toggle" } else { "toggle-switch failover-toggle is-disabled" },
                        title: i18n.t("Enable or disable automatic failover for this subscription"),
                        span { class: "failover-toggle-label", "{i18n.t(\"Auto Failover\")}" }
                        input {
                            r#type: "checkbox",
                            id: "failover-enabled-toggle",
                            checked: enabled,
                            disabled: selected.is_none(),
                            onchange: on_toggle,
                        }
                        span { class: "slider" }
                    }
                    button {
                        class: "btn-icon failover-rules-btn",
                        title: i18n.t("Auto Failover rules"),
                        "aria-label": i18n.t("Auto Failover rules"),
                        onclick: move |_| show_rules.set(true),
                        i { class: "fa-solid fa-circle-question" }
                    }
                }
            }
            div { class: "view-body",
            if let Some(subscription) = selected.as_ref() {
                div { class: "failover-card",
                    div { class: "failover-card-header",
                        div { class: "failover-sub-name",
                            strong { "{subscription.name}" }
                            span { "{subscription.url}" }
                        }
                        span { class: "failover-badge {badge_class}", "{badge_text}" }
                    }
                    if running_here && status.running {
                        if let Some(node_name) = status.node_name.as_deref() {
                            p { class: "failover-running-node",
                                i { class: "fa-solid fa-satellite-dish" }
                                span { "{i18n.t(\"Running node\")}: {node_name}" }
                            }
                        }
                    }
                }
                div { class: "failover-card",
                    div { class: "failover-card-header",
                        h3 { "{i18n.t(\"Failover groups\")}" }
                        div { class: "failover-card-actions",
                            div { class: "failover-checks",
                                button {
                                    class: "failover-check-toggle",
                                    title: i18n.t("Checks to run"),
                                    "aria-label": i18n.t("Checks to run"),
                                    "aria-expanded": checks_open().to_string(),
                                    onclick: move |_| checks_open.set(!checks_open()),
                                    i { class: "fa-solid fa-list-check" }
                                    span { "{checks_summary}" }
                                    i { class: "fa-solid fa-chevron-down" }
                                }
                                if checks_open() {
                                    div {
                                        class: "failover-check-backdrop",
                                        onclick: move |_| checks_open.set(false),
                                    }
                                    div { class: "failover-check-menu",
                                        for row in check_rows {
                                            label {
                                                key: "{row.key}",
                                                class: "failover-check-row",
                                                input {
                                                    r#type: "checkbox",
                                                    checked: row.checked,
                                                    onchange: move |event| {
                                                        row.on_toggle.call(event.checked())
                                                    },
                                                }
                                                span { "{i18n.t(row.label)}" }
                                            }
                                        }
                                    }
                                }
                            }
                            label {
                                class: "failover-interval",
                                title: i18n.t("Automatic failover test interval"),
                                span { "{i18n.t(\"Test every\")}" }
                                input {
                                    class: "form-input failover-interval-input",
                                    r#type: "number",
                                    min: "1",
                                    max: "{MAX_TEST_INTERVAL_MINUTES}",
                                    value: "{test_interval}",
                                    "aria-label": i18n.t("Automatic failover test interval"),
                                    onchange: on_interval,
                                }
                                span { "{i18n.t(\"min\")}" }
                            }
                        }
                    }
                    p { class: "failover-description",
                        "{i18n.t(\"Each group is an ordered chain of a primary node and its backups. Only the active group is used.\")}"
                    }
                    // The create action is always the first tile; the groups
                    // that already exist are listed to its right. Selecting a
                    // tab only chooses what is being edited — it never
                    // activates the group, which needs its own button.
                    div { class: "failover-groups-bar",
                        button {
                            class: "failover-group-create",
                            disabled: selected.is_none(),
                            title: i18n.t("New group"),
                            "aria-label": i18n.t("New group"),
                            onclick: on_new_group,
                            i { class: "fa-solid fa-plus" }
                            span { "{i18n.t(\"New group\")}" }
                        }
                        if !group_tabs.is_empty() {
                            div { class: "failover-group-tabs",
                                for tab in group_tabs {
                                    div {
                                        key: "{tab.id}",
                                        class: if selected_tab_id == Some(tab.id) { "failover-group-tab selected" } else { "failover-group-tab" },
                                        button {
                                            class: "failover-group-tab-name",
                                            onclick: move |_| selected_group.set(tab.id),
                                            if tab.active {
                                                i { class: "fa-solid fa-circle-check" }
                                            }
                                            span { "{tab.name}" }
                                        }
                                        button {
                                            class: "failover-group-tab-test",
                                            title: i18n.t("Test group"),
                                            "aria-label": i18n.t("Test group"),
                                            disabled: (testing_group)().is_some(),
                                            onclick: move |_| tab.on_test.call(()),
                                            if (testing_group)() == Some(tab.id) {
                                                i { class: "fa-solid fa-rotate fa-spin" }
                                            } else {
                                                i { class: "fa-solid fa-vial" }
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            span { class: "failover-group-none",
                                "{i18n.t(\"No failover groups yet. Create one to add a primary and backups.\")}"
                            }
                        }
                    }
                    if let Some(group) = group {
                        // The highlighted header is the only indicator of which
                        // group the monitor follows.
                        div {
                            class: if group.active { "failover-group-header active" } else { "failover-group-header" },
                            input {
                                class: "form-input failover-group-name",
                                r#type: "text",
                                value: "{group.name}",
                                placeholder: "{i18n.t(\"Group name\")}",
                                "aria-label": i18n.t("Group name"),
                                onchange: on_rename,
                            }
                            if group.active {
                                span { class: "failover-group-active",
                                    i { class: "fa-solid fa-circle-check" }
                                    "{i18n.t(\"Active group\")}"
                                }
                            } else {
                                button {
                                    class: "btn-primary small",
                                    title: i18n.t("Enable this group for automatic failover"),
                                    onclick: on_activate,
                                    i { class: "fa-solid fa-circle-play" }
                                    "{i18n.t(\"Activate group\")}"
                                }
                            }
                            button {
                                class: "btn-icon",
                                title: "{i18n.t(\"Delete group\")}",
                                "aria-label": "{i18n.t(\"Delete group\")}",
                                onclick: on_delete,
                                i { class: "fa-solid fa-trash" }
                            }
                        }
                        if !group.active {
                            p { class: "failover-description warning",
                                "{i18n.t(\"This group is not active. Activate it to use its chain for automatic failover.\")}"
                            }
                        }
                        if !enabled {
                            p { class: "failover-description",
                                "{i18n.t(\"Turn on Auto Failover to use this chain.\")}"
                            }
                        } else if selected_valid_len < 2 {
                            p { class: "failover-description warning",
                                "{i18n.t(\"Add at least two nodes to enable automatic failover.\")}"
                            }
                        } else {
                            p { class: "failover-description",
                                "{i18n.t(\"The best healthy backup replaces the primary when its checks fail.\")}"
                            }
                        }
                        if chain_rows.is_empty() {
                            div { class: "failover-empty",
                                i { class: "fa-solid fa-shuffle" }
                                p { "{i18n.t(\"No failover chain yet. Add the primary node below.\")}" }
                            }
                        } else {
                            div { class: "failover-chain",
                                for row in chain_rows {
                                    div {
                                        class: if row.missing { "failover-node-row missing" } else { "failover-node-row" },
                                        key: "{row.key}",
                                        div {
                                            class: if row.primary { "failover-node-marker primary" } else { "failover-node-marker" },
                                            "{row.number}"
                                        }
                                        div { class: "failover-node-info",
                                            div { class: "failover-node-heading",
                                                strong { class: "failover-node-name", "{row.name}" }
                                                span { class: "failover-node-detail", "{row.detail}" }
                                            }
                                            if !row.probes.is_empty() {
                                                div { class: "failover-probes",
                                                    for badge in row.probes.iter() {
                                                        span {
                                                            class: "{badge.class}",
                                                            title: "{badge.title}",
                                                            "{badge.text}"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        span {
                                            class: if row.primary { "failover-role primary" } else { "failover-role" },
                                            "{row.label}"
                                        }
                                        div { class: "failover-row-actions",
                                            if !row.primary {
                                                button {
                                                    class: "btn-icon",
                                                    title: "{i18n.t(\"Set as primary\")}",
                                                    "aria-label": "{i18n.t(\"Set as primary\")}",
                                                    disabled: row.locked,
                                                    onclick: move |_| row.on_set_primary.call(()),
                                                    i { class: "fa-solid fa-star" }
                                                }
                                            }
                                            button {
                                                class: "btn-icon",
                                                title: "{i18n.t(\"Move up\")}",
                                                "aria-label": "{i18n.t(\"Move up\")}",
                                                disabled: !row.can_move_up,
                                                onclick: move |_| row.on_move_up.call(()),
                                                i { class: "fa-solid fa-arrow-up" }
                                            }
                                            button {
                                                class: "btn-icon",
                                                title: "{i18n.t(\"Move down\")}",
                                                "aria-label": "{i18n.t(\"Move down\")}",
                                                disabled: !row.can_move_down,
                                                onclick: move |_| row.on_move_down.call(()),
                                                i { class: "fa-solid fa-arrow-down" }
                                            }
                                            button {
                                                class: "btn-icon",
                                                title: "{i18n.t(\"Remove from chain\")}",
                                                "aria-label": "{i18n.t(\"Remove from chain\")}",
                                                disabled: row.locked,
                                                onclick: move |_| row.on_remove.call(()),
                                                i { class: "fa-solid fa-trash" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "failover-add-row",
                            if available.is_empty() {
                                span { class: "failover-add-empty",
                                    "{i18n.t(\"No other nodes are available in this subscription.\")}"
                                }
                            } else {
                                i { class: "fa-solid fa-plus failover-add-icon" }
                                Select {
                                    id: "failover-node-select",
                                    class: "proxy-sort-select failover-node-select",
                                    title: i18n.t("Node to add to the failover chain"),
                                    aria_label: i18n.t("Node to add to the failover chain"),
                                    value: add_key.clone(),
                                    options: available
                                        .iter()
                                        .map(|node| {
                                            SelectOption::new(
                                                subscription_node_key(node),
                                                node.name.clone(),
                                            )
                                        })
                                        .collect::<Vec<_>>(),
                                    onchange: move |value: String| picked.set(value),
                                }
                                button {
                                    class: "btn-secondary",
                                    style: "width: auto; padding: 9px 16px",
                                    disabled: add_key.is_empty(),
                                    onclick: move |_| {
                                        if let Some(handler) = add_handler {
                                            handler.call(());
                                        }
                                    },
                                    "{i18n.t(\"Add to chain\")}"
                                }
                            }
                        }
                    } else {
                        div { class: "failover-empty",
                            i { class: "fa-solid fa-shuffle" }
                            p {
                                "{i18n.t(\"No failover groups yet. Create one to add a primary and backups.\")}"
                            }
                        }
                    }
                }
            } else {
                div { class: "failover-empty-card",
                    i { class: "fa-solid fa-shuffle" }
                    p { "{i18n.t(\"Select a subscription in Subscribes to configure failover.\")}" }
                }
            }
            if show_rules() {
                div {
                    class: "modal-overlay active",
                    id: "failover-rules-modal",
                    role: "dialog",
                    "aria-modal": "true",
                    div { class: "modal failover-rules-modal",
                        div { class: "modal-header",
                            h3 { "{i18n.t(\"Auto Failover Rules\")}" }
                            button {
                                class: "modal-close",
                                "aria-label": "{i18n.t(\"Close dialog\")}",
                                onclick: move |_| show_rules.set(false),
                                i { class: "fa-solid fa-xmark" }
                            }
                        }
                        div { class: "modal-body",
                            ol { class: "failover-rules-list",
                                for rule in FAILOVER_RULES {
                                    li { "{i18n.t(rule)}" }
                                }
                            }
                            p { class: "failover-rules-note",
                                "{i18n.t(\"Replacement decisions run only when the check selection is All tests; a partial selection is diagnostic.\")}"
                            }
                        }
                    }
                }
            }
            }
        }
    }
}

/// Builds one display row per chain entry.
///
/// Every row captures a copy of the chain it was rendered from, so a click
/// saves the chain with exactly one edit applied; the revision bump re-renders
/// the page from the database.
#[allow(clippy::too_many_arguments)]
fn chain_rows(
    database: &Arc<Database>,
    proxy_core: &Arc<ProxyCoreService>,
    logs: AppLog,
    i18n: &I18n,
    group: &FailoverGroup,
    selected_node_key: Option<&str>,
    subscription_id: i64,
    nodes_by_key: &HashMap<String, SubscriptionNode>,
    probe_results: &ChainResults<'_>,
    data_revision: Signal<u64>,
) -> Vec<ChainRowData> {
    let group_id = group.id;
    // The in-use node is the primary; show it first even when the stored chain
    // still has another node at position 0 (the background task normalizes
    // the stored order shortly after a selection change).
    let primary_key =
        selected_node_key.filter(|key| group.nodes.iter().any(|node_key| node_key == key));
    let mut ordered_nodes = Vec::with_capacity(group.nodes.len());
    if let Some(primary) = primary_key {
        ordered_nodes.push(primary.to_string());
    }
    for key in &group.nodes {
        if Some(key.as_str()) != primary_key {
            ordered_nodes.push(key.clone());
        }
    }
    // Only the group containing the node in use can move the live connection;
    // editing another group's order just saves the chain.
    let switching = primary_key.is_some();
    let mut rows = Vec::with_capacity(ordered_nodes.len());
    let mut backup_number = 0_usize;
    for (index, key) in ordered_nodes.iter().enumerate() {
        let primary = Some(key.as_str()) == primary_key;
        let label = if primary {
            i18n.t("Primary").to_string()
        } else {
            backup_number += 1;
            format!("{} {backup_number}", i18n.t("Backup"))
        };
        let node = nodes_by_key.get(key);
        let name = node.map(|node| node.name.clone()).unwrap_or_else(|| {
            i18n.t("Node is not available for the selected core")
                .to_string()
        });
        // The address is intentionally omitted; the protocol alone keeps
        // the row compact next to the test results.
        let detail = node.map(|node| node.protocol.clone()).unwrap_or_default();
        let probes = probe_badges(i18n, key, probe_results);

        let edit_order = ordered_nodes.clone();
        let previous_primary = edit_order.first().cloned();
        let edit = |mutate: fn(&mut Vec<String>, usize)| {
            let mut next = edit_order.clone();
            let previous_primary = previous_primary.clone();
            let database_for_edit = Arc::clone(database);
            let switch_core = Arc::clone(proxy_core);
            let mut revision = data_revision;
            EventHandler::new(move |_: ()| {
                mutate(&mut next, index);
                // Moving a node into position 0 — or moving the primary down —
                // changes which node is the primary. The new primary is saved
                // as the selection and the running core moves to it.
                let next_primary = next.first().cloned();
                let primary_changed =
                    switching && next_primary.is_some() && next_primary != previous_primary;
                if primary_changed
                    && !select_primary(
                        &database_for_edit,
                        &switch_core,
                        subscription_id,
                        next_primary.as_deref().unwrap_or_default(),
                        logs,
                    )
                {
                    return;
                }
                if database_for_edit
                    .set_failover_group_nodes(group_id, &next)
                    .is_ok()
                {
                    revision.with_mut(|revision| *revision += 1);
                }
            })
        };
        let can_move_up = index > 0;
        rows.push(ChainRowData {
            key: key.clone(),
            number: index + 1,
            label,
            name,
            detail,
            primary,
            missing: node.is_none(),
            locked: primary,
            can_move_up,
            can_move_down: index + 1 < ordered_nodes.len(),
            on_move_up: edit(|chain, index| {
                if index > 0 {
                    chain.swap(index, index - 1);
                }
            }),
            on_move_down: edit(|chain, index| {
                if index + 1 < chain.len() {
                    chain.swap(index, index + 1);
                }
            }),
            on_set_primary: edit(|chain, index| {
                if index > 0 && index < chain.len() {
                    let node = chain.remove(index);
                    chain.insert(0, node);
                }
            }),
            on_remove: edit(|chain, index| {
                if index < chain.len() {
                    chain.remove(index);
                }
            }),
            probes,
        });
    }
    rows
}

/// Makes `node_key` the primary of `subscription_id`.
///
/// The selection is saved immediately so the background monitor agrees with
/// the new chain order; a running core serving this subscription moves to the
/// node in the background.
fn select_primary(
    database: &Arc<Database>,
    proxy_core: &Arc<ProxyCoreService>,
    subscription_id: i64,
    node_key: &str,
    logs: AppLog,
) -> bool {
    if database
        .select_subscription_node(subscription_id, node_key)
        .is_err()
    {
        return false;
    }
    let status = proxy_core.status();
    if !status.running || status.subscription_id != Some(subscription_id) {
        return true;
    }
    let switch_database = Arc::clone(database);
    let switch_core = Arc::clone(proxy_core);
    let switch_key = node_key.to_string();
    spawn_forever(async move {
        let result = tokio::task::spawn_blocking(move || {
            switch_core.switch_to_node(&switch_database, subscription_id, &switch_key)
        })
        .await;
        match result {
            Ok(Ok((_status, restarted))) => logs.record(
                LogLevel::Success,
                "Failover",
                format!(
                    "Switched to the new primary node{}.",
                    if restarted { " (core restarted)" } else { "" }
                ),
            ),
            Ok(Err(message)) => logs.record(
                LogLevel::Error,
                "Failover",
                format!("Could not switch to the new primary node: {message}"),
            ),
            Err(error) => logs.record(
                LogLevel::Error,
                "Failover",
                format!("Could not switch to the new primary node: {error}"),
            ),
        }
    });
    true
}

/// Turns the shared per-node results into the small badges next to a name.
///
/// The values come from whichever page measured them last: the Failover
/// cycle, the Dashboard's Test All or the Network page. A check that has never
/// run for the node stays hidden instead of showing a misleading failure.
fn probe_badges(i18n: &I18n, key: &str, results: &ChainResults<'_>) -> Vec<ProbeBadge> {
    if results
        .running
        .get(key)
        .is_some_and(|checks| !checks.is_empty())
    {
        return vec![ProbeBadge {
            class: "failover-probe testing".to_string(),
            text: i18n.t("Testing...").to_string(),
            title: i18n.t("Connectivity test running").to_string(),
        }];
    }
    let ok = |text: String, title: String| ProbeBadge {
        class: "failover-probe ok".to_string(),
        text,
        title,
    };
    let muted = |text: &str, title: String| ProbeBadge {
        class: "failover-probe muted".to_string(),
        text: text.to_string(),
        title,
    };
    let failed = |text: &str, title: String| ProbeBadge {
        class: "failover-probe failed".to_string(),
        text: text.to_string(),
        title,
    };

    let network = results.network.get(key);
    let mut badges = Vec::with_capacity(6);

    match results.latencies.get(key) {
        Some(text) if text == "Failed" => {
            badges.push(failed("Failed", i18n.t("Latency test failed").to_string()));
        }
        Some(text) => {
            badges.push(ok(text.clone(), i18n.t("Latency").to_string()));
        }
        None => {}
    }

    let google = network.and_then(|results| results.google_exit.as_ref());
    // The latency probe also reports the exit, and both publish into their own
    // shared maps; either source identifies the exit country.
    let exit_country = results
        .exits
        .get(key)
        .and_then(|exit| exit.country_code.clone())
        .or_else(|| {
            google
                .and_then(|result| result.as_ref().ok())
                .and_then(|exit| exit.country_code.clone())
        });
    if let Some(code) = exit_country.as_deref() {
        badges.push(ProbeBadge {
            class: "failover-probe flag".to_string(),
            text: country_flag(code).unwrap_or_else(|| code.to_ascii_uppercase()),
            title: country_name(code)
                .map(str::to_string)
                .unwrap_or_else(|| code.to_ascii_uppercase()),
        });
    } else if let Some(Err(error)) = google {
        badges.push(muted("—", error.clone()));
    }

    match network.and_then(|results| results.google_ping.as_ref()) {
        Some(Ok(milliseconds)) => {
            badges.push(ok(
                format!("G {milliseconds} ms"),
                i18n.t("Google connectivity").to_string(),
            ));
        }
        Some(Err(error)) => {
            badges.push(muted("G —", error.clone()));
        }
        None => {}
    }

    // IPPure reports where the exit is and how human its traffic looks.
    match network.and_then(|results| results.ippure.as_ref()) {
        Some(Ok(ippure)) => {
            if let Some(code) = ippure.country_code.as_deref() {
                badges.push(ProbeBadge {
                    class: "failover-probe flag".to_string(),
                    text: country_flag(code).unwrap_or_else(|| code.to_ascii_uppercase()),
                    title: ippure
                        .place
                        .clone()
                        .or_else(|| country_name(code).map(str::to_string))
                        .unwrap_or_else(|| code.to_ascii_uppercase()),
                });
            }
            match (ippure.human_ratio, ippure.bot_ratio) {
                (Some(human), Some(bot)) => badges.push(ProbeBadge {
                    class: "failover-probe ratio".to_string(),
                    text: format!("{human:.0}% / {bot:.0}%"),
                    title: i18n.t("Human / Bot ratio").to_string(),
                }),
                (Some(human), None) => badges.push(ProbeBadge {
                    class: "failover-probe ratio".to_string(),
                    text: format!("{human:.0}% {}", i18n.t("human")),
                    title: i18n.t("Human / Bot ratio").to_string(),
                }),
                (None, Some(bot)) => badges.push(ProbeBadge {
                    class: "failover-probe ratio".to_string(),
                    text: format!("{bot:.0}% {}", i18n.t("bot")),
                    title: i18n.t("Human / Bot ratio").to_string(),
                }),
                (None, None) if ippure.country_code.is_none() => {
                    badges.push(muted("IP —", i18n.t("IPPure check failed").to_string()));
                }
                (None, None) => {}
            }
        }
        Some(Err(error)) => badges.push(muted("IP —", error.clone())),
        None => {}
    }

    match network.and_then(|results| results.dns.as_ref()) {
        Some(Ok(data)) => {
            let verdict = data.verdict(exit_country.as_deref());
            badges.push(ProbeBadge {
                class: format!("failover-probe {}", dns_class(verdict)),
                text: dns_text(verdict).to_string(),
                title: i18n.t(verdict.label()).to_string(),
            });
        }
        Some(Err(error)) => badges.push(muted("DNS —", error.clone())),
        None => {}
    }

    badges
}

fn dns_class(verdict: DnsLeakVerdict) -> &'static str {
    match verdict {
        DnsLeakVerdict::Protected => "ok",
        DnsLeakVerdict::Mixed => "warn",
        DnsLeakVerdict::Leaking => "failed",
    }
}

fn dns_text(verdict: DnsLeakVerdict) -> &'static str {
    match verdict {
        DnsLeakVerdict::Protected => "DNS OK",
        DnsLeakVerdict::Mixed => "DNS ?",
        DnsLeakVerdict::Leaking => "DNS LEAK",
    }
}

/// Runs the Dashboard's Test All / Network page's Test flow for every node of
/// a group.
///
/// Latency and the Google exit use the same Proxies pipeline as the Dashboard
/// (which also persists them for the Proxies grid), and Google exit, IPPure,
/// DNS leak and Service Access use the same check functions as the Network
/// page. Every result lands in the shared per-node store, so the group's
/// badges and the other pages update exactly like a manual test.
#[allow(clippy::too_many_arguments)]
async fn run_group_tests(
    database: Arc<Database>,
    proxy_core: Arc<ProxyCoreService>,
    subscription: Subscription,
    group: FailoverGroup,
    shared: SharedTestResults,
    proxy_ui: ProxyTestUi,
    network_ui: NetworkTestUi,
    logs: AppLog,
    i18n: I18n,
) {
    let engine = proxy_core.active_engine(&database);
    let result_persist = NodeResultPersistence {
        database: Arc::clone(&database),
        subscription_id: subscription.id,
        engine: engine.clone(),
    };
    let nodes = filter_nodes_for_engine(
        Some(&engine),
        parse_subscription_nodes(&subscription.raw_config),
    );
    let node_names = Arc::new(
        nodes
            .iter()
            .map(|node| (subscription_node_key(node), node.name.clone()))
            .collect::<HashMap<_, _>>(),
    );
    let status = proxy_core.status();
    let running_here = status.running && status.subscription_id == Some(subscription.id);
    let provider = (network_ui.provider)();
    let ip_provider = (network_ui.ip_provider)();
    let services = (network_ui.services)();
    for key in &group.nodes {
        if !nodes.iter().any(|node| &subscription_node_key(node) == key) {
            continue;
        }
        // Same as the Dashboard's Test All: latency and the exit through the
        // Proxies pipeline.
        start_test_run_with_i18n(
            TestKind::Latency,
            vec![key.clone()],
            Arc::clone(&proxy_core),
            Arc::clone(&database),
            subscription.clone(),
            false,
            proxy_ui,
            logs,
            Arc::clone(&node_names),
            i18n,
        );
        // Same target choice as the Network page: the running core serves the
        // selected node, every other node gets a temporary core.
        let target =
            if running_here && subscription.selected_node_key.as_deref() == Some(key.as_str()) {
                match status.socks_port {
                    Some(port) => ProbeTarget::Running(port),
                    None => temporary_target(&proxy_core, &database, &subscription, key),
                }
            } else {
                temporary_target(&proxy_core, &database, &subscription, key)
            };
        tokio::join!(
            check_google(
                target.clone(),
                shared,
                key.clone(),
                logs,
                Some(result_persist.clone()),
            ),
            check_ippure(
                target.clone(),
                shared,
                key.clone(),
                ip_provider,
                logs,
                Some(result_persist.clone()),
            ),
            check_dns(target.clone(), shared, key.clone(), provider, logs),
            check_services(target, shared, key.clone(), services.clone(), logs),
        );
    }
}

fn temporary_target(
    proxy_core: &Arc<ProxyCoreService>,
    database: &Arc<Database>,
    subscription: &Subscription,
    node_key: &str,
) -> ProbeTarget {
    ProbeTarget::Node(Box::new(NodeProbe::new(
        Arc::clone(proxy_core),
        Arc::clone(database),
        subscription.clone(),
        node_key.to_string(),
    )))
}

/// Chooses which node the add selector shows.
///
/// An explicit pick survives chain edits. Otherwise the node currently in use
/// is preselected when it is not already part of the chain, and the first
/// available node is the last resort.
fn default_add_key(available: &[SubscriptionNode], picked: &str, active: Option<&str>) -> String {
    if !picked.is_empty()
        && available
            .iter()
            .any(|node| subscription_node_key(node) == picked)
    {
        return picked.to_string();
    }
    active
        .filter(|key| {
            available
                .iter()
                .any(|node| subscription_node_key(node) == *key)
        })
        .map(str::to_string)
        .or_else(|| available.first().map(subscription_node_key))
        .unwrap_or_default()
}

/// Appends the picked node to a group's chain.
fn add_handler(
    database: &Arc<Database>,
    group_id: i64,
    chain: Vec<String>,
    key: String,
    data_revision: Signal<u64>,
) -> EventHandler<()> {
    let database = Arc::clone(database);
    let mut revision = data_revision;
    EventHandler::new(move |_: ()| {
        if key.is_empty() || chain.contains(&key) {
            return;
        }
        let mut next = chain.clone();
        next.push(key.clone());
        if database.set_failover_group_nodes(group_id, &next).is_ok() {
            revision.with_mut(|revision| *revision += 1);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> SubscriptionNode {
        SubscriptionNode {
            name: name.to_string(),
            protocol: "vless".to_string(),
            transport: "ws".to_string(),
            tls: "tls".to_string(),
            address: format!("{name}.example"),
        }
    }

    #[test]
    fn the_add_selector_prefers_the_node_in_use() {
        let first = node("A");
        let second = node("B");
        let available = vec![first.clone(), second.clone()];
        let active = subscription_node_key(&second);

        assert_eq!(default_add_key(&available, "", Some(&active)), active);

        // An explicit pick wins over the active node.
        let picked = subscription_node_key(&first);
        assert_eq!(default_add_key(&available, &picked, Some(&active)), picked);

        // The active node is already in the chain, so only the other node is
        // available and becomes the default.
        let only_first = vec![first.clone()];
        assert_eq!(
            default_add_key(&only_first, "", Some(&active)),
            subscription_node_key(&first)
        );

        assert_eq!(default_add_key(&[], "missing", Some("active")), "");
    }
}
