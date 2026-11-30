//! Configure the failover groups of the selected subscription.
//!
//! Each group is a named, ordered chain of node keys stored in SQLite. The
//! first entry is the primary node and the rest are backups; the background
//! monitor in [`crate::services::failover`] follows the group marked active
//! and moves the running core along it when the connection stops working.
//! Editing happens here and is saved immediately.

use std::{collections::HashMap, sync::Arc};

use dioxus::prelude::*;

use crate::i18n::I18n;
use crate::services::{
    database::{Database, FailoverGroup},
    proxy_core::ProxyCoreService,
    subscription_manager::{
        filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key, SubscriptionNode,
    },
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
    can_move_up: bool,
    can_move_down: bool,
    on_move_up: EventHandler<()>,
    on_move_down: EventHandler<()>,
    on_remove: EventHandler<()>,
}

#[component]
pub fn FailoverPage() -> Element {
    let database = use_context::<Arc<Database>>();
    let data_revision = use_context::<Signal<u64>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let i18n = use_context::<I18n>();
    let _revision = data_revision();
    let mut picked = use_signal(String::new);
    let mut selected_group = use_signal(|| 0_i64);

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
    let group = groups
        .iter()
        .find(|group| group.id == selected_group_id)
        .or_else(|| groups.first());
    let selected_tab_id = group.map(|group| group.id);
    let group_tabs = groups
        .iter()
        .map(|group| (group.id, group.name.clone(), group.active))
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
    let add_key = if available
        .iter()
        .any(|node| subscription_node_key(node) == picked_key)
    {
        picked_key
    } else {
        available
            .first()
            .map(subscription_node_key)
            .unwrap_or_default()
    };

    let chain_rows = group
        .map(|group| chain_rows(&database, &i18n, group, &nodes_by_key, data_revision))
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
    let mut activate_revision = data_revision;
    let on_activate = move |_: MouseEvent| {
        if current_group_id == 0 || current_subscription_id == 0 {
            return;
        }
        if activate_database
            .set_active_failover_group(current_subscription_id, current_group_id)
            .is_ok()
        {
            activate_revision.with_mut(|revision| *revision += 1);
        }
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
            }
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
                        if !groups.is_empty() {
                            div { class: "failover-group-tabs",
                                for (tab_id, tab_name, tab_active) in group_tabs {
                                    button {
                                        key: "{tab_id}",
                                        class: if selected_tab_id == Some(tab_id) { "failover-group-tab selected" } else { "failover-group-tab" },
                                        onclick: move |_| selected_group.set(tab_id),
                                        if tab_active {
                                            i { class: "fa-solid fa-circle-check" }
                                        }
                                        span { "{tab_name}" }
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
                                "{i18n.t(\"The connection moves to the next node after repeated failures.\")}"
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
                                            strong { class: "failover-node-name", "{row.name}" }
                                            span { class: "failover-node-detail", "{row.detail}" }
                                        }
                                        span {
                                            class: if row.primary { "failover-role primary" } else { "failover-role" },
                                            "{row.label}"
                                        }
                                        div { class: "failover-row-actions",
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
                                select {
                                    id: "failover-node-select",
                                    class: "proxy-sort-select failover-node-select",
                                    title: i18n.t("Node to add to the failover chain"),
                                    "aria-label": i18n.t("Node to add to the failover chain"),
                                    value: "{add_key}",
                                    onchange: move |event| picked.set(event.value()),
                                    for node in available.iter() {
                                        option {
                                            value: "{subscription_node_key(node)}",
                                            selected: subscription_node_key(node) == add_key,
                                            "{node.name}"
                                        }
                                    }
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
        }
    }
}

/// Builds one display row per chain entry.
///
/// Every row captures a copy of the chain it was rendered from, so a click
/// saves the chain with exactly one edit applied; the revision bump re-renders
/// the page from the database.
fn chain_rows(
    database: &Arc<Database>,
    i18n: &I18n,
    group: &FailoverGroup,
    nodes_by_key: &HashMap<String, SubscriptionNode>,
    data_revision: Signal<u64>,
) -> Vec<ChainRowData> {
    let group_id = group.id;
    group
        .nodes
        .iter()
        .enumerate()
        .map(|(index, key)| {
            let node = nodes_by_key.get(key);
            let label = if index == 0 {
                i18n.t("Primary").to_string()
            } else {
                format!("{} {index}", i18n.t("Backup"))
            };
            let name = node.map(|node| node.name.clone()).unwrap_or_else(|| {
                i18n.t("Node is not available for the selected core")
                    .to_string()
            });
            let detail = node
                .map(|node| format!("{} · {}", node.protocol, node.address))
                .unwrap_or_default();

            let edit = |mutate: fn(&mut Vec<String>, usize)| {
                let database = Arc::clone(database);
                let mut revision = data_revision;
                let mut next = group.nodes.clone();
                EventHandler::new(move |_: ()| {
                    mutate(&mut next, index);
                    if database.set_failover_group_nodes(group_id, &next).is_ok() {
                        revision.with_mut(|revision| *revision += 1);
                    }
                })
            };

            ChainRowData {
                key: key.clone(),
                number: index + 1,
                label,
                name,
                detail,
                primary: index == 0,
                missing: node.is_none(),
                can_move_up: index > 0,
                can_move_down: index + 1 < group.nodes.len(),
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
                on_remove: edit(|chain, index| {
                    if index < chain.len() {
                        chain.remove(index);
                    }
                }),
            }
        })
        .collect()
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
