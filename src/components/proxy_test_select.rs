//! Batch test selector shown in the Proxy Nodes toolbar.
//!
//! The toolbar keeps one empty-by-default dropdown instead of two permanent
//! buttons. Picking an action starts that batch run and leaves the selector on
//! the empty option, so the same entry point can be used again afterwards.

use dioxus::prelude::*;

use crate::{
    components::select::{Select, SelectOption},
    i18n::I18n,
};

/// An action offered by the batch test selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyTestAction {
    Latency,
    Speed,
    IpCheck,
    AllTests,
}

impl ProxyTestAction {
    fn value(self) -> &'static str {
        match self {
            ProxyTestAction::Latency => "latency",
            ProxyTestAction::Speed => "speed",
            ProxyTestAction::IpCheck => "ip_check",
            ProxyTestAction::AllTests => "all_tests",
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct ProxyTestSelectProps {
    /// Disables the selector while a batch run is already active.
    pub disabled: bool,
    /// The batch action currently running, if any.
    pub running: Option<ProxyTestAction>,
    /// Called when the user picks one of the test actions.
    pub on_test: EventHandler<ProxyTestAction>,
}

/// Empty-by-default dropdown that runs a batch latency or speed test.
#[component]
pub fn ProxyTestSelect(props: ProxyTestSelectProps) -> Element {
    let i18n = use_context::<I18n>();
    let current_label = match props.running {
        Some(ProxyTestAction::Latency) => i18n.t("Testing latency..."),
        Some(ProxyTestAction::Speed) => i18n.t("Testing speed..."),
        Some(ProxyTestAction::IpCheck) => i18n.t("Testing IP check..."),
        Some(ProxyTestAction::AllTests) => i18n.t("Testing all tests..."),
        None => i18n.t("Batch test"),
    };
    let on_test = props.on_test;

    rsx! {
        Select {
            id: "proxy-test-select",
            class: "proxy-sort-select",
            title: i18n.t("Test latency or speed for all nodes"),
            aria_label: i18n.t("Batch test nodes"),
            disabled: props.disabled,
            value: String::new(),
            options: vec![
                SelectOption::new("", current_label),
                SelectOption::new(ProxyTestAction::Latency.value(), i18n.t("Test Latency")),
                SelectOption::new(ProxyTestAction::Speed.value(), i18n.t("Speed Test All")),
                SelectOption::new(ProxyTestAction::IpCheck.value(), i18n.t("IP Check")),
                SelectOption::new(ProxyTestAction::AllTests.value(), i18n.t("Test All")),
            ],
            onchange: move |value: String| match value.as_str() {
                "latency" => on_test.call(ProxyTestAction::Latency),
                "speed" => on_test.call(ProxyTestAction::Speed),
                "ip_check" => on_test.call(ProxyTestAction::IpCheck),
                "all_tests" => on_test.call(ProxyTestAction::AllTests),
                _ => {}
            },
        }
    }
}
