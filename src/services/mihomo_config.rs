//! Generates the Clash YAML configuration mihomo runs with.
//!
//! This module is intentionally independent from [`super::sing_box_config`]
//! and [`super::xray_config`]: each engine translates a subscription into its
//! own format, and a change meant for one core cannot alter another one's
//! config.

use std::{collections::HashMap, net::IpAddr};

use base64::Engine;
use percent_encoding::percent_decode_str;
use serde_json::{json, Map, Value};

use super::{
    geo_assets::geo_asset_directory,
    mihomo_settings::MihomoSettings,
    subscription_manager::{
        decode_subscription, parse_proxy_uri, subscription_node_key, SubscriptionNode,
    },
};

/// The subset of a generated config the runtime needs after validation.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedConfig {
    pub config: Value,
    /// Loopback mixed inbound port (SOCKS and HTTP on the same port).
    pub mixed_port: u16,
    /// Mixed inbound exposed to the LAN, when enabled.
    pub lan_port: Option<u16>,
    pub node_name: Option<String>,
    /// Loopback Clash API port used for traffic totals and live switching.
    pub api_port: Option<u16>,
    /// Present when a select group carrying every supported node is used.
    pub hot_switch: Option<HotSwitch>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HotSwitch {
    pub api_port: u16,
    /// Name of the select proxy group controlled through the Clash API.
    pub selector: String,
    pub selected_tag: String,
    pub nodes: Vec<HotNode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HotNode {
    pub key: String,
    pub name: Option<String>,
    pub tag: String,
}

const PROXY_GROUP: &str = "proxy";
const DIRECT_TARGET: &str = "DIRECT";
const REJECT_TARGET: &str = "REJECT";
const NODE_TAG_PREFIX: &str = "cloak-node-";
const GEOSITE_FILE: &str = "geosite.dat";
const GEOIP_FILE: &str = "geoip.dat";

struct NodeCandidate {
    key: String,
    name: String,
    proxy: Value,
}

/// Builds the config of the main core.
///
/// With an `api_port` every supported node is kept in the proxies list and
/// wrapped in a `select` proxy group, so the running process can switch nodes
/// through the Clash API. The selected node is listed first in the group so it
/// is the default choice without an API call at startup. Without an API port
/// (temporary test cores) only the selected node is emitted.
pub fn prepare_with_settings(
    raw_subscription: &str,
    selected_node_key: Option<&str>,
    mixed_port: u16,
    lan_port: Option<u16>,
    api_port: Option<u16>,
    settings: &MihomoSettings,
) -> Result<PreparedConfig, String> {
    let payload = decode_subscription(raw_subscription);
    let mut candidates = collect_candidates(&payload);
    if candidates.is_empty() {
        return Err("The subscription has no nodes that mihomo can run.".to_string());
    }

    let selected_index = match selected_node_key {
        Some(key) => candidates
            .iter()
            .position(|node| node.key == key)
            .ok_or_else(|| "The selected node cannot be run by mihomo.".to_string())?,
        None => 0,
    };
    let node_name = Some(candidates[selected_index].name.clone());

    let (proxies, groups, hot_switch) = match api_port {
        Some(api_port) => {
            let mut proxies = Vec::with_capacity(candidates.len());
            let mut hot_nodes = Vec::with_capacity(candidates.len());
            let mut selected_tag = String::new();
            for (index, node) in candidates.iter_mut().enumerate() {
                let tag = format!("{NODE_TAG_PREFIX}{index}");
                if index == selected_index {
                    selected_tag = tag.clone();
                }
                node.proxy["name"] = json!(tag);
                hot_nodes.push(HotNode {
                    key: node.key.clone(),
                    name: Some(node.name.clone()),
                    tag,
                });
                proxies.push(node.proxy.clone());
            }

            // Put the selected node first: Clash select groups start on their
            // first member, so the first start routes correctly without an API
            // call.
            let mut group_members = Vec::with_capacity(hot_nodes.len());
            group_members.push(selected_tag.clone());
            for node in &hot_nodes {
                if node.tag != selected_tag {
                    group_members.push(node.tag.clone());
                }
            }
            let group = json!({
                "name": PROXY_GROUP,
                "type": "select",
                "proxies": group_members
            });
            let hot_switch = Some(HotSwitch {
                api_port,
                selector: PROXY_GROUP.to_string(),
                selected_tag,
                nodes: hot_nodes,
            });
            (proxies, vec![group], hot_switch)
        }
        None => {
            let mut selected = candidates.swap_remove(selected_index);
            selected.proxy["name"] = json!(PROXY_GROUP);
            let mut proxies = vec![selected.proxy];
            for mut node in candidates {
                node.proxy["name"] = json!(format!("{NODE_TAG_PREFIX}{}", proxies.len()));
                proxies.push(node.proxy);
            }
            (proxies, Vec::new(), None)
        }
    };

    Ok(PreparedConfig {
        config: build_config(
            settings,
            proxies,
            groups,
            mixed_port,
            lan_port,
            api_port,
            settings.routing_mode.as_str(),
        ),
        mixed_port,
        lan_port,
        node_name,
        api_port,
        hot_switch,
    })
}

/// Builds a minimal config for a single node test.
///
/// TUN, LAN, routing rules, the sniffer and the Clash API are omitted so
/// dozens of temporary cores can run side by side without extra privileges.
pub fn prepare_for_test(
    raw_subscription: &str,
    selected_node_key: Option<&str>,
    mixed_port: u16,
    settings: &MihomoSettings,
) -> Result<PreparedConfig, String> {
    let payload = decode_subscription(raw_subscription);
    let mut selected = select_test_candidate(&payload, selected_node_key)?;
    selected.proxy["name"] = json!(PROXY_GROUP);
    let node_name = Some(selected.name);
    let config = json!({
        "mixed-port": mixed_port,
        "allow-lan": false,
        "bind-address": "127.0.0.1",
        "mode": "rule",
        "log-level": settings.log_level,
        "ipv6": settings.ipv6_enabled,
        "dns": {
            "enable": true,
            "ipv6": settings.ipv6_enabled,
            "nameserver": ["system"]
        },
        "proxies": [selected.proxy],
        "profile": {
            "store-selected": false,
            "store-fake-ip": false
        },
        "rules": [format!("MATCH,{PROXY_GROUP}")]
    });
    Ok(PreparedConfig {
        config,
        mixed_port,
        lan_port: None,
        node_name,
        api_port: None,
        hot_switch: None,
    })
}

fn build_config(
    settings: &MihomoSettings,
    proxies: Vec<Value>,
    groups: Vec<Value>,
    mixed_port: u16,
    lan_port: Option<u16>,
    api_port: Option<u16>,
    mode: &str,
) -> Value {
    let mut config = Map::new();
    config.insert("mixed-port".to_string(), json!(mixed_port));
    // The main loopback port stays loopback-only; the LAN listener below is
    // added separately when LAN access is enabled.
    config.insert("allow-lan".to_string(), json!(false));
    config.insert("bind-address".to_string(), json!("127.0.0.1"));
    // `rule` mode is always used so the `proxy` select group stays in charge;
    // global and direct routing are expressed through the generated rules.
    config.insert("mode".to_string(), json!("rule"));
    config.insert("log-level".to_string(), json!(settings.log_level));
    config.insert("ipv6".to_string(), json!(settings.ipv6_enabled));
    // Use the shared V2Fly `.dat` geodata files in the app's geo directory.
    config.insert("geodata-mode".to_string(), json!(true));
    config.insert("unified-delay".to_string(), json!(true));
    config.insert("tcp-concurrent".to_string(), json!(true));
    config.insert("dns".to_string(), build_dns(settings, mode));
    config.insert("proxies".to_string(), Value::Array(proxies));
    if !groups.is_empty() {
        config.insert("proxy-groups".to_string(), Value::Array(groups));
    }
    config.insert("rules".to_string(), json!(build_rules(settings, mode)));
    config.insert("sniffer".to_string(), build_sniffer(settings));
    config.insert(
        "profile".to_string(),
        json!({
            "store-selected": settings.store_selected,
            "store-fake-ip": settings.fake_dns_enabled
        }),
    );

    if let Some(lan_port) = lan_port {
        config.insert(
            "listeners".to_string(),
            json!([{
                "name": "cloak-lan",
                "type": "mixed",
                "port": lan_port,
                "listen": "0.0.0.0",
                "udp": true
            }]),
        );
    }

    if settings.tun_enabled {
        config.insert(
            "tun".to_string(),
            json!({
                "enable": true,
                "stack": settings.tun_stack,
                "device": settings.tun_name,
                "mtu": settings.tun_mtu,
                "auto-route": settings.tun_auto_route,
                "auto-detect-interface": settings.tun_auto_detect_interface,
                "strict-route": settings.tun_strict_route,
                "dns-hijack": ["any:53"]
            }),
        );
    }

    if let Some(api_port) = api_port {
        config.insert(
            "external-controller".to_string(),
            json!(format!("127.0.0.1:{api_port}")),
        );
    }
    Value::Object(config)
}

fn build_dns(settings: &MihomoSettings, mode: &str) -> Value {
    let local = non_empty(settings.local_dns.trim()).unwrap_or("system");
    let remote = non_empty(settings.remote_dns.trim()).unwrap_or(local);
    let geosite_available = geo_asset_directory().join(GEOSITE_FILE).is_file();

    let mut dns = Map::new();
    dns.insert("enable".to_string(), json!(true));
    dns.insert("ipv6".to_string(), json!(settings.ipv6_enabled));
    dns.insert(
        "enhanced-mode".to_string(),
        json!(if settings.fake_dns_enabled {
            "fake-ip"
        } else {
            "redir-host"
        }),
    );
    if settings.fake_dns_enabled {
        dns.insert(
            "fake-ip-range".to_string(),
            json!(settings.fake_dns_ipv4_pool),
        );
        if settings.ipv6_enabled && !settings.fake_dns_ipv6_pool.trim().is_empty() {
            dns.insert(
                "fake-ip-range6".to_string(),
                json!(settings.fake_dns_ipv6_pool.trim()),
            );
        }
    }
    if let Some(address) = dns_ip_host(local) {
        dns.insert("default-nameserver".to_string(), json!([address]));
    }
    dns.insert("nameserver".to_string(), json!([remote]));
    if remote != local && local != "system" {
        // Resolve proxy server hostnames locally instead of through the proxy.
        dns.insert("proxy-server-nameserver".to_string(), json!([local]));
    }
    if mode == "rule" && settings.bypass_cn {
        let mut policy = Map::new();
        if geosite_available {
            policy.insert("geosite:cn".to_string(), json!([local]));
        }
        policy.insert("+.cn".to_string(), json!([local]));
        dns.insert("nameserver-policy".to_string(), Value::Object(policy));
    }
    Value::Object(dns)
}

/// Extracts a plain IP address from a DNS server setting, when it has one.
fn dns_ip_host(value: &str) -> Option<String> {
    if value == "system" || value.contains("://") {
        return None;
    }
    let authority = value.split(['/', '?']).next().unwrap_or(value);
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|character| character.is_ascii_digit()) => host,
        _ => authority,
    };
    host.parse::<IpAddr>()
        .ok()
        .map(|address| address.to_string())
}

fn build_sniffer(settings: &MihomoSettings) -> Value {
    if !settings.sniffing_enabled {
        return json!({"enable": false});
    }
    json!({
        "enable": true,
        "sniff": {
            "HTTP": {"ports": [80, "8080-8880"], "override-destination": true},
            "TLS": {"ports": [443, 8443]}
        }
    })
}

fn build_rules(settings: &MihomoSettings, mode: &str) -> Vec<String> {
    let directory = geo_asset_directory();
    let geosite_available = directory.join(GEOSITE_FILE).is_file();
    let geoip_available = directory.join(GEOIP_FILE).is_file();

    if mode == "global" {
        return vec![format!("MATCH,{PROXY_GROUP}")];
    }
    if mode == "direct" {
        return vec![format!("MATCH,{DIRECT_TARGET}")];
    }

    let mut rules = Vec::new();
    for rule in custom_rules(&settings.custom_rules) {
        rules.push(rule);
    }
    if settings.block_quic {
        rules.push(format!(
            "AND,((NETWORK,UDP),(DST-PORT,443)),{REJECT_TARGET}"
        ));
    }
    if settings.block_ads && geosite_available {
        rules.push(format!("GEOSITE,category-ads-all,{REJECT_TARGET}"));
    }
    if settings.bypass_private {
        for cidr in [
            "10.0.0.0/8",
            "100.64.0.0/10",
            "127.0.0.0/8",
            "169.254.0.0/16",
            "172.16.0.0/12",
            "192.168.0.0/16",
        ] {
            rules.push(format!("IP-CIDR,{cidr},{DIRECT_TARGET},no-resolve"));
        }
        for cidr in ["::1/128", "fc00::/7", "fe80::/10"] {
            rules.push(format!("IP-CIDR6,{cidr},{DIRECT_TARGET},no-resolve"));
        }
    }
    if settings.bypass_cn {
        if geosite_available {
            rules.push(format!("GEOSITE,cn,{DIRECT_TARGET}"));
        }
        if geoip_available {
            rules.push(format!("GEOIP,CN,{DIRECT_TARGET},no-resolve"));
        }
        rules.push(format!("DOMAIN-SUFFIX,cn,{DIRECT_TARGET}"));
    }
    rules.push(format!("MATCH,{PROXY_GROUP}"));
    rules
}

fn custom_rules(text: &str) -> Vec<String> {
    let mut rules = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(destination), Some(target)) = (parts.next(), parts.next()) else {
            continue;
        };
        if parts.next().is_some() || !valid_rule_destination(destination) {
            continue;
        }
        let target = match target {
            "direct" => DIRECT_TARGET,
            "proxy" => PROXY_GROUP,
            "block" => REJECT_TARGET,
            _ => continue,
        };
        if let Some((address, prefix)) = destination.split_once('/') {
            let kind = if address.parse::<std::net::Ipv4Addr>().is_ok() {
                "IP-CIDR"
            } else {
                "IP-CIDR6"
            };
            rules.push(format!("{kind},{address}/{prefix},{target},no-resolve"));
        } else if let Ok(address) = destination.parse::<IpAddr>() {
            match address {
                IpAddr::V4(address) => {
                    rules.push(format!("IP-CIDR,{address}/32,{target},no-resolve"))
                }
                IpAddr::V6(address) => {
                    rules.push(format!("IP-CIDR6,{address}/128,{target},no-resolve"))
                }
            }
        } else {
            rules.push(format!("DOMAIN-SUFFIX,{destination},{target}"));
        }
    }
    rules
}

fn valid_rule_destination(value: &str) -> bool {
    if let Some((address, prefix)) = value.split_once('/') {
        return match address.parse::<IpAddr>() {
            Ok(IpAddr::V4(_)) => prefix.parse::<u8>().is_ok_and(|prefix| prefix <= 32),
            Ok(IpAddr::V6(_)) => prefix.parse::<u8>().is_ok_and(|prefix| prefix <= 128),
            Err(_) => false,
        };
    }
    value.parse::<IpAddr>().is_ok() || valid_domain_name(value)
}

fn valid_domain_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && !value.starts_with('.')
        && !value.ends_with('.')
        && value
            .split('.')
            .all(|label| !label.is_empty() && label.len() <= 63)
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_')
        })
}

fn non_empty(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}

fn collect_candidates(payload: &str) -> Vec<NodeCandidate> {
    if let Ok(value) = serde_json::from_str::<Value>(payload) {
        return json_candidates(&value);
    }

    let mut candidates = Vec::new();
    for line in payload.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        if let Some(candidate) = uri_candidate(line) {
            candidates.push(candidate);
        }
    }
    if !candidates.is_empty() {
        return candidates;
    }

    yaml_candidates(payload)
}

fn json_candidates(value: &Value) -> Vec<NodeCandidate> {
    let entries = value
        .get("outbounds")
        .or_else(|| value.get("outbound"))
        .and_then(Value::as_array)
        .or_else(|| value.as_array());
    let Some(entries) = entries else {
        return Vec::new();
    };

    let mut candidates = Vec::new();
    for entry in entries {
        if entry.get("type").and_then(Value::as_str).is_some() {
            if let Some(candidate) = sing_box_json_candidate(entry) {
                candidates.push(candidate);
            }
        } else if entry.get("protocol").and_then(Value::as_str).is_some() {
            candidates.extend(xray_json_candidates(entry));
        }
    }
    candidates
}

fn sing_box_json_candidate(entry: &Value) -> Option<NodeCandidate> {
    let original_protocol = entry.get("type")?.as_str()?;
    let protocol = original_protocol.to_ascii_lowercase();
    if !is_mihomo_protocol(&protocol) {
        return None;
    }
    let address = entry
        .get("server")
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if address.is_empty() {
        return None;
    }
    let name = entry
        .get("tag")
        .or_else(|| entry.get("remarks"))
        .and_then(Value::as_str)
        .filter(|tag| !tag.is_empty())
        .unwrap_or(&address)
        .to_string();
    let key = node_key(original_protocol, &name, &address);
    let proxy = clash_from_sing_box(entry, &protocol, &address)?;
    Some(NodeCandidate { key, name, proxy })
}

fn clash_from_sing_box(entry: &Value, protocol: &str, address: &str) -> Option<Value> {
    let port = json_port(entry.get("server_port"))?;
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("server".to_string(), json!(address));
    proxy.insert("port".to_string(), json!(port));
    proxy.insert("udp".to_string(), json!(true));

    match protocol {
        "vless" => {
            proxy.insert("type".to_string(), json!("vless"));
            proxy.insert("uuid".to_string(), json!(entry.get("uuid")?.as_str()?));
            if let Some(flow) = entry.get("flow").and_then(Value::as_str) {
                proxy.insert("flow".to_string(), json!(flow));
            }
            if let Some(encoding) = entry.get("packet_encoding").and_then(Value::as_str) {
                if matches!(encoding, "xudp" | "packetaddr") {
                    proxy.insert("packet-encoding".to_string(), json!(encoding));
                }
            }
        }
        "vmess" => {
            proxy.insert("type".to_string(), json!("vmess"));
            proxy.insert("uuid".to_string(), json!(entry.get("uuid")?.as_str()?));
            proxy.insert(
                "alterId".to_string(),
                json!(entry.get("alter_id").and_then(Value::as_u64).unwrap_or(0)),
            );
            proxy.insert(
                "cipher".to_string(),
                json!(entry
                    .get("security")
                    .and_then(Value::as_str)
                    .unwrap_or("auto")),
            );
        }
        "trojan" => {
            proxy.insert("type".to_string(), json!("trojan"));
            proxy.insert(
                "password".to_string(),
                json!(entry.get("password")?.as_str()?),
            );
        }
        "shadowsocks" | "ss" => {
            proxy.insert("type".to_string(), json!("ss"));
            proxy.insert("cipher".to_string(), json!(entry.get("method")?.as_str()?));
            proxy.insert(
                "password".to_string(),
                json!(entry.get("password")?.as_str()?),
            );
            if let Some(plugin) = entry.get("plugin").and_then(Value::as_str) {
                let (name, options) = match plugin {
                    "obfs-local" | "simple-obfs" => ("obfs", entry.get("plugin_opts")),
                    "v2ray-plugin" => ("v2ray-plugin", entry.get("plugin_opts")),
                    _ => ("", None),
                };
                if !name.is_empty() {
                    proxy.insert("plugin".to_string(), json!(name));
                    if let Some(options) = options.and_then(Value::as_str).and_then(plugin_options)
                    {
                        proxy.insert("plugin-opts".to_string(), Value::Object(options));
                    }
                }
            }
        }
        "socks" => {
            proxy.insert("type".to_string(), json!("socks5"));
            insert_credentials(&mut proxy, entry);
        }
        "http" => {
            proxy.insert("type".to_string(), json!("http"));
            insert_credentials(&mut proxy, entry);
        }
        "hysteria2" | "hy2" => {
            proxy.insert("type".to_string(), json!("hysteria2"));
            proxy.insert(
                "password".to_string(),
                json!(entry.get("password")?.as_str()?),
            );
            if let Some(obfs) = entry.get("obfs").and_then(Value::as_object) {
                if let Some(kind) = obfs.get("type").and_then(Value::as_str) {
                    proxy.insert("obfs".to_string(), json!(kind));
                }
                if let Some(password) = obfs.get("password").and_then(Value::as_str) {
                    proxy.insert("obfs-password".to_string(), json!(password));
                }
            }
            if let Some(up) = entry.get("up_mbps").and_then(Value::as_u64) {
                proxy.insert("up".to_string(), json!(format!("{up} Mbps")));
            }
            if let Some(down) = entry.get("down_mbps").and_then(Value::as_u64) {
                proxy.insert("down".to_string(), json!(format!("{down} Mbps")));
            }
        }
        "tuic" => {
            proxy.insert("type".to_string(), json!("tuic"));
            proxy.insert("uuid".to_string(), json!(entry.get("uuid")?.as_str()?));
            proxy.insert(
                "password".to_string(),
                json!(entry.get("password")?.as_str()?),
            );
            if let Some(control) = entry.get("congestion_control").and_then(Value::as_str) {
                proxy.insert("congestion-controller".to_string(), json!(control));
            }
            if let Some(mode) = entry.get("udp_relay_mode").and_then(Value::as_str) {
                proxy.insert("udp-relay-mode".to_string(), json!(mode));
            }
        }
        "anytls" => {
            proxy.insert("type".to_string(), json!("anytls"));
            proxy.insert(
                "password".to_string(),
                json!(entry.get("password")?.as_str()?),
            );
        }
        _ => return None,
    }

    let tls = entry.get("tls").and_then(Value::as_object);
    if let Some(tls) = tls {
        let enabled = tls
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(matches!(
                protocol,
                "trojan" | "hysteria2" | "tuic" | "anytls"
            ));
        if enabled {
            insert_clash_tls(&mut proxy, protocol, tls)?;
        }
    } else if matches!(protocol, "trojan" | "hysteria2" | "tuic" | "anytls") {
        proxy.insert("tls".to_string(), json!(true));
        proxy.insert("sni".to_string(), json!(address));
    }

    if matches!(protocol, "vless" | "vmess" | "trojan") {
        if let Some(transport) = entry.get("transport").and_then(Value::as_object) {
            insert_clash_transport_object(&mut proxy, transport)?;
        }
    } else if matches!(protocol, "hysteria2" | "tuic" | "anytls" | "socks" | "http") {
        // These protocols carry TLS in Clash fields only; their sing-box
        // transport, if any, is not a Clash transport.
        if let Some(transport) = entry.get("transport").and_then(Value::as_object) {
            if protocol != "http" {
                insert_clash_transport_object(&mut proxy, transport)?;
            }
        }
    }
    Some(Value::Object(proxy))
}

fn insert_credentials(proxy: &mut Map<String, Value>, entry: &Value) {
    if let Some(username) = entry
        .get("username")
        .or_else(|| entry.get("user"))
        .and_then(Value::as_str)
    {
        proxy.insert("username".to_string(), json!(username));
    }
    if let Some(password) = entry
        .get("password")
        .or_else(|| entry.get("pass"))
        .and_then(Value::as_str)
    {
        proxy.insert("password".to_string(), json!(password));
    }
}

/// Copies sing-box TLS fields into their Clash equivalents.
fn insert_clash_tls(
    proxy: &mut Map<String, Value>,
    protocol: &str,
    tls: &serde_json::Map<String, Value>,
) -> Option<()> {
    proxy.insert("tls".to_string(), json!(true));
    let sni_key = if matches!(protocol, "vless" | "vmess") {
        "servername"
    } else {
        "sni"
    };
    if let Some(server_name) = tls.get("server_name").and_then(Value::as_str) {
        proxy.insert(sni_key.to_string(), json!(server_name));
    }
    if tls.get("insecure").and_then(Value::as_bool) == Some(true) {
        proxy.insert("skip-cert-verify".to_string(), json!(true));
    }
    if let Some(alpn) = tls.get("alpn").and_then(Value::as_array) {
        let values = alpn
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !values.is_empty() {
            proxy.insert("alpn".to_string(), json!(values));
        }
    }
    if let Some(fingerprint) = tls
        .get("utls")
        .and_then(|utls| utls.get("fingerprint"))
        .and_then(Value::as_str)
    {
        proxy.insert("client-fingerprint".to_string(), json!(fingerprint));
    }
    if let Some(reality) = tls.get("reality").and_then(Value::as_object) {
        if reality.get("enabled").and_then(Value::as_bool) != Some(false) {
            let mut options = Map::new();
            if let Some(public_key) = reality.get("public_key").and_then(Value::as_str) {
                options.insert("public-key".to_string(), json!(public_key));
            }
            if let Some(short_id) = reality.get("short_id").and_then(Value::as_str) {
                options.insert("short-id".to_string(), json!(short_id));
            }
            if !options.is_empty() {
                proxy.insert("reality-opts".to_string(), Value::Object(options));
                proxy
                    .entry("client-fingerprint".to_string())
                    .or_insert_with(|| json!("chrome"));
            }
        }
    }
    Some(())
}

/// Copies a sing-box transport object into Clash network options.
fn insert_clash_transport_object(
    proxy: &mut Map<String, Value>,
    transport: &serde_json::Map<String, Value>,
) -> Option<()> {
    let kind = transport
        .get("type")
        .and_then(Value::as_str)?
        .to_ascii_lowercase();
    match kind.as_str() {
        "ws" => {
            proxy.insert("network".to_string(), json!("ws"));
            let mut options = Map::new();
            if let Some(path) = transport.get("path").and_then(Value::as_str) {
                options.insert("path".to_string(), json!(path));
            }
            if let Some(host) = transport
                .get("headers")
                .and_then(|headers| headers.get("Host"))
                .and_then(Value::as_str)
            {
                options.insert("headers".to_string(), json!({"Host": host}));
            }
            if !options.is_empty() {
                proxy.insert("ws-opts".to_string(), Value::Object(options));
            }
        }
        "grpc" => {
            proxy.insert("network".to_string(), json!("grpc"));
            let service = transport
                .get("service_name")
                .and_then(Value::as_str)
                .unwrap_or("");
            proxy.insert(
                "grpc-opts".to_string(),
                json!({"grpc-service-name": service}),
            );
        }
        "http" | "h2" => {
            proxy.insert("network".to_string(), json!("h2"));
            let mut options = Map::new();
            if let Some(path) = transport.get("path").and_then(Value::as_str) {
                options.insert("path".to_string(), json!(path));
            }
            if let Some(hosts) = transport.get("host").and_then(Value::as_array) {
                options.insert("host".to_string(), Value::Array(hosts.clone()));
            } else if let Some(host) = transport.get("host").and_then(Value::as_str) {
                options.insert("host".to_string(), json!([host]));
            }
            if !options.is_empty() {
                proxy.insert("h2-opts".to_string(), Value::Object(options));
            }
        }
        "tcp" | "raw" => {}
        _ => return None,
    }
    Some(())
}

fn xray_json_candidates(entry: &Value) -> Vec<NodeCandidate> {
    let Some(original_protocol) = entry.get("protocol").and_then(Value::as_str) else {
        return Vec::new();
    };
    let protocol = original_protocol.to_ascii_lowercase();
    if !is_mihomo_protocol(&protocol) {
        return Vec::new();
    }
    let stream = entry.get("streamSettings");
    let Some(transport) = xray_stream_to_clash(stream) else {
        return Vec::new();
    };
    let settings = entry.get("settings").unwrap_or(&Value::Null);

    let mut candidates = Vec::new();
    if let Some(servers) = settings.get("vnext").and_then(Value::as_array) {
        for server in servers {
            let Some(address) = server.get("address").and_then(Value::as_str) else {
                continue;
            };
            let Some(port) = json_port(server.get("port")) else {
                continue;
            };
            let users = server
                .get("users")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if users.is_empty() {
                continue;
            }
            for user in users {
                let mut proxy = Map::new();
                proxy.insert("name".to_string(), json!(""));
                proxy.insert("server".to_string(), json!(address));
                proxy.insert("port".to_string(), json!(port));
                proxy.insert("udp".to_string(), json!(true));
                match protocol.as_str() {
                    "vless" => {
                        let Some(id) = user.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        proxy.insert("type".to_string(), json!("vless"));
                        proxy.insert("uuid".to_string(), json!(id));
                        if let Some(flow) = user.get("flow").and_then(Value::as_str) {
                            proxy.insert("flow".to_string(), json!(flow));
                        }
                        if let Some(encoding) = user.get("packetEncoding").and_then(Value::as_str) {
                            if matches!(encoding, "xudp" | "packet" | "packetaddr") {
                                proxy.insert(
                                    "packet-encoding".to_string(),
                                    json!(if encoding == "xudp" {
                                        "xudp"
                                    } else {
                                        "packetaddr"
                                    }),
                                );
                            }
                        }
                    }
                    "vmess" => {
                        let Some(id) = user.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        proxy.insert("type".to_string(), json!("vmess"));
                        proxy.insert("uuid".to_string(), json!(id));
                        proxy.insert(
                            "cipher".to_string(),
                            json!(user
                                .get("security")
                                .and_then(Value::as_str)
                                .unwrap_or("auto")),
                        );
                        proxy.insert(
                            "alterId".to_string(),
                            json!(user.get("alterId").and_then(Value::as_u64).unwrap_or(0)),
                        );
                    }
                    _ => continue,
                }
                apply_xray_stream(&mut proxy, &protocol, stream, &transport);
                let name = user
                    .get("email")
                    .and_then(Value::as_str)
                    .filter(|email| !email.is_empty())
                    .unwrap_or(address)
                    .to_string();
                let key = node_key(original_protocol, &name, address);
                candidates.push(NodeCandidate {
                    key,
                    name,
                    proxy: Value::Object(proxy),
                });
            }
        }
        return candidates;
    }

    if let Some(servers) = settings.get("servers").and_then(Value::as_array) {
        for server in servers {
            let Some(address) = server.get("address").and_then(Value::as_str) else {
                continue;
            };
            let Some(port) = json_port(server.get("port")) else {
                continue;
            };
            let mut proxy = Map::new();
            proxy.insert("name".to_string(), json!(""));
            proxy.insert("server".to_string(), json!(address));
            proxy.insert("port".to_string(), json!(port));
            proxy.insert("udp".to_string(), json!(true));
            match protocol.as_str() {
                "trojan" => {
                    let Some(password) = server.get("password").and_then(Value::as_str) else {
                        continue;
                    };
                    proxy.insert("type".to_string(), json!("trojan"));
                    proxy.insert("password".to_string(), json!(password));
                }
                "shadowsocks" | "ss" => {
                    let Some(method) = server.get("method").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(password) = server.get("password").and_then(Value::as_str) else {
                        continue;
                    };
                    proxy.insert("type".to_string(), json!("ss"));
                    proxy.insert("cipher".to_string(), json!(method));
                    proxy.insert("password".to_string(), json!(password));
                }
                "socks" | "socks5" | "http" | "https" => {
                    let is_socks = protocol.starts_with("socks");
                    proxy.insert(
                        "type".to_string(),
                        json!(if is_socks { "socks5" } else { "http" }),
                    );
                    if let Some(users) = server.get("users").and_then(Value::as_array) {
                        if let Some(user) = users.first() {
                            if let Some(username) = user
                                .get("user")
                                .or_else(|| user.get("username"))
                                .and_then(Value::as_str)
                            {
                                proxy.insert("username".to_string(), json!(username));
                            }
                            if let Some(password) = user
                                .get("pass")
                                .or_else(|| user.get("password"))
                                .and_then(Value::as_str)
                            {
                                proxy.insert("password".to_string(), json!(password));
                            }
                        }
                    }
                }
                _ => continue,
            }
            apply_xray_stream(&mut proxy, &protocol, stream, &transport);
            let name = entry
                .get("tag")
                .or_else(|| entry.get("remarks"))
                .and_then(Value::as_str)
                .filter(|tag| !tag.is_empty())
                .unwrap_or(address)
                .to_string();
            let key = node_key(original_protocol, &name, address);
            candidates.push(NodeCandidate {
                key,
                name,
                proxy: Value::Object(proxy),
            });
        }
    }
    candidates
}

struct ClashTransport {
    network: Option<&'static str>,
    path: Option<String>,
    host: Option<String>,
    service_name: Option<String>,
}

fn xray_stream_to_clash(stream: Option<&Value>) -> Option<ClashTransport> {
    let Some(stream) = stream else {
        return Some(ClashTransport {
            network: None,
            path: None,
            host: None,
            service_name: None,
        });
    };
    let network = stream
        .get("network")
        .and_then(Value::as_str)
        .unwrap_or("tcp")
        .to_ascii_lowercase();
    match network.as_str() {
        "tcp" | "raw" => Some(ClashTransport {
            network: None,
            path: None,
            host: None,
            service_name: None,
        }),
        "ws" => {
            let options = stream.get("wsSettings").unwrap_or(&Value::Null);
            Some(ClashTransport {
                network: Some("ws"),
                path: options
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                host: options
                    .get("headers")
                    .and_then(|headers| headers.get("Host"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                service_name: None,
            })
        }
        "grpc" => {
            let service = stream
                .get("grpcSettings")
                .and_then(|options| options.get("serviceName"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(ClashTransport {
                network: Some("grpc"),
                path: None,
                host: None,
                service_name: Some(service),
            })
        }
        "http" | "h2" => {
            let options = stream.get("httpSettings").unwrap_or(&Value::Null);
            Some(ClashTransport {
                network: Some("h2"),
                path: options
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                host: options
                    .get("host")
                    .and_then(Value::as_array)
                    .and_then(|hosts| hosts.first())
                    .and_then(Value::as_str)
                    .map(str::to_string),
                service_name: None,
            })
        }
        _ => None,
    }
}

fn apply_xray_stream(
    proxy: &mut Map<String, Value>,
    protocol: &str,
    stream: Option<&Value>,
    transport: &ClashTransport,
) {
    if let Some(network) = transport.network {
        proxy.insert("network".to_string(), json!(network));
        match network {
            "ws" => {
                let mut options = Map::new();
                if let Some(path) = transport.path.as_deref() {
                    options.insert("path".to_string(), json!(path));
                }
                if let Some(host) = transport.host.as_deref() {
                    options.insert("headers".to_string(), json!({"Host": host}));
                }
                if !options.is_empty() {
                    proxy.insert("ws-opts".to_string(), Value::Object(options));
                }
            }
            "grpc" => {
                proxy.insert(
                    "grpc-opts".to_string(),
                    json!({"grpc-service-name": transport.service_name.as_deref().unwrap_or("")}),
                );
            }
            "h2" => {
                let mut options = Map::new();
                if let Some(path) = transport.path.as_deref() {
                    options.insert("path".to_string(), json!(path));
                }
                if let Some(host) = transport.host.as_deref() {
                    options.insert("host".to_string(), json!([host]));
                }
                if !options.is_empty() {
                    proxy.insert("h2-opts".to_string(), Value::Object(options));
                }
            }
            _ => {}
        }
    }

    let Some(stream) = stream else {
        if matches!(protocol, "trojan") {
            proxy.insert("tls".to_string(), json!(true));
        }
        return;
    };
    let security = stream
        .get("security")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_ascii_lowercase();
    if security != "tls" && security != "reality" {
        if protocol == "trojan" {
            proxy.insert("tls".to_string(), json!(true));
        }
        return;
    }
    let options = stream
        .get(if security == "reality" {
            "realitySettings"
        } else {
            "tlsSettings"
        })
        .unwrap_or(&Value::Null);
    proxy.insert("tls".to_string(), json!(true));
    let sni_key = if matches!(protocol, "vless" | "vmess") {
        "servername"
    } else {
        "sni"
    };
    if let Some(server_name) = options.get("serverName").and_then(Value::as_str) {
        proxy.insert(sni_key.to_string(), json!(server_name));
    }
    if options
        .get("allowInsecure")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        proxy.insert("skip-cert-verify".to_string(), json!(true));
    }
    if let Some(alpn) = options.get("alpn").and_then(Value::as_array) {
        let values = alpn
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !values.is_empty() {
            proxy.insert("alpn".to_string(), json!(values));
        }
    }
    if let Some(fingerprint) = options.get("fingerprint").and_then(Value::as_str) {
        proxy.insert("client-fingerprint".to_string(), json!(fingerprint));
    }
    if security == "reality" {
        let mut reality = Map::new();
        if let Some(public_key) = options.get("publicKey").and_then(Value::as_str) {
            reality.insert("public-key".to_string(), json!(public_key));
        }
        if let Some(short_id) = options.get("shortId").and_then(Value::as_str) {
            reality.insert("short-id".to_string(), json!(short_id));
        }
        if !reality.is_empty() {
            proxy.insert("reality-opts".to_string(), Value::Object(reality));
            proxy
                .entry("client-fingerprint".to_string())
                .or_insert_with(|| json!("chrome"));
        }
    }
}

fn uri_candidate(uri: &str) -> Option<NodeCandidate> {
    let display = parse_proxy_uri(uri)?;
    let proxy = proxy_from_uri(uri).ok()?;
    let key = subscription_node_key(&display);
    Some(NodeCandidate {
        key,
        name: display.name,
        proxy,
    })
}

fn proxy_from_uri(uri: &str) -> Result<Value, String> {
    let (scheme, _) = uri
        .split_once("://")
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    match scheme.to_ascii_lowercase().as_str() {
        "vless" => vless_proxy(uri),
        "vmess" => vmess_proxy(uri),
        "trojan" => trojan_proxy(uri),
        "ss" => shadowsocks_proxy(uri),
        "hysteria2" | "hy2" => hysteria2_proxy(uri),
        "tuic" => tuic_proxy(uri),
        "anytls" => anytls_proxy(uri),
        "socks" | "socks5" => socks_proxy(uri),
        "http" | "https" => http_proxy(uri),
        other => Err(format!("{other} nodes are not supported by mihomo.")),
    }
}

struct LinkParts {
    userinfo: String,
    host: String,
    port: u16,
    query: HashMap<String, String>,
}

fn parse_link(uri: &str) -> Result<LinkParts, String> {
    let (_, rest) = uri
        .split_once("://")
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    let (rest, _) = rest.split_once('#').unwrap_or((rest, ""));
    let (authority, query_text) = rest.split_once('?').unwrap_or((rest, ""));
    let (userinfo, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, host_port)) => (
            percent_decode_str(userinfo)
                .decode_utf8_lossy()
                .into_owned(),
            host_port,
        ),
        None => (String::new(), authority),
    };
    let (host, port) = split_host_port(host_port)?;
    Ok(LinkParts {
        userinfo,
        host,
        port,
        query: parse_query(query_text),
    })
}

fn split_host_port(authority: &str) -> Result<(String, u16), String> {
    let authority = authority.split('/').next().unwrap_or(authority);
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| format!("Invalid IPv6 address in proxy link: {authority}"))?;
        let port = match after.strip_prefix(':') {
            Some(port) => port
                .parse()
                .map_err(|_| format!("Invalid port in proxy link: {authority}"))?,
            None => return Err(format!("Missing port in proxy link: {authority}")),
        };
        return Ok((host.to_string(), port));
    }
    if matches!(
        authority.parse::<std::net::IpAddr>(),
        Ok(std::net::IpAddr::V6(_))
    ) {
        return Err(format!("Missing port in proxy link: {authority}"));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|character| character.is_ascii_digit()) => Ok((
            host.to_string(),
            port.parse()
                .map_err(|_| format!("Invalid port in proxy link: {authority}"))?,
        )),
        _ => Err(format!("Missing port in proxy link: {authority}")),
    }
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            (
                percent_decode_str(key)
                    .decode_utf8_lossy()
                    .to_ascii_lowercase(),
                percent_decode_str(value).decode_utf8_lossy().into_owned(),
            )
        })
        .collect()
}

fn query<'a>(query: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    query
        .get(key)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
}

fn query_bool(query: &HashMap<String, String>, keys: &[&str]) -> bool {
    keys.iter().any(|key| {
        query
            .get(*key)
            .is_some_and(|value| matches!(value.as_str(), "1" | "true"))
    })
}

fn vless_proxy(uri: &str) -> Result<Value, String> {
    let link = parse_link(uri)?;
    if link.userinfo.is_empty() {
        return Err("VLESS link is missing its user id.".to_string());
    }
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("vless"));
    proxy.insert("server".to_string(), json!(link.host));
    proxy.insert("port".to_string(), json!(link.port));
    proxy.insert("uuid".to_string(), json!(link.userinfo));
    proxy.insert("udp".to_string(), json!(true));
    if let Some(flow) = query(&link.query, "flow") {
        proxy.insert("flow".to_string(), json!(flow));
    }
    if let Some(encoding) = query(&link.query, "packetencoding") {
        if matches!(encoding, "xudp" | "packet" | "packetaddr") {
            proxy.insert(
                "packet-encoding".to_string(),
                json!(if encoding == "xudp" {
                    "xudp"
                } else {
                    "packetaddr"
                }),
            );
        }
    }
    insert_uri_transport(&mut proxy, &link.query)?;
    insert_uri_tls(&mut proxy, &link.query, &link.host, "servername", false);
    Ok(Value::Object(proxy))
}

fn vmess_proxy(uri: &str) -> Result<Value, String> {
    let encoded = uri
        .split_once("://")
        .map(|(_, rest)| rest)
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    let encoded = encoded.split('#').next().unwrap_or(encoded);
    let decoded = decode_base64(encoded)
        .ok_or_else(|| "VMess link payload is not valid base64.".to_string())?;
    let payload: Value = serde_json::from_str(&decoded)
        .map_err(|error| format!("Invalid VMess link payload: {error}"))?;
    let address = string_field(&payload, "add")
        .ok_or_else(|| "VMess link is missing its server address.".to_string())?;
    let port = json_port(payload.get("port"))
        .ok_or_else(|| "VMess link is missing its server port.".to_string())?;
    let id = string_field(&payload, "id")
        .ok_or_else(|| "VMess link is missing its user id.".to_string())?;

    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("vmess"));
    proxy.insert("server".to_string(), json!(address));
    proxy.insert("port".to_string(), json!(port));
    proxy.insert("uuid".to_string(), json!(id));
    proxy.insert(
        "alterId".to_string(),
        json!(payload.get("aid").and_then(Value::as_u64).unwrap_or(0)),
    );
    proxy.insert(
        "cipher".to_string(),
        json!(string_field(&payload, "scy").unwrap_or_else(|| "auto".to_string())),
    );
    proxy.insert("udp".to_string(), json!(true));

    let mut params = HashMap::new();
    for key in ["network", "net", "security", "tls", "pbk", "sid", "spx"] {
        if let Some(value) = string_field(&payload, key) {
            params.insert(key.to_string(), value);
        }
    }
    for key in ["sni", "fp", "alpn"] {
        if let Some(value) = string_field(&payload, key) {
            params.insert(key.to_string(), value);
        }
    }
    let network = string_field(&payload, "net").unwrap_or_else(|| "tcp".to_string());
    let path = string_field(&payload, "path");
    let host = string_field(&payload, "host");
    let service_name = string_field(&payload, "servicename");
    if let Some(tls) = string_field(&payload, "tls") {
        // v2rayN-style VMess JSON carries `tls` as the TLS flag; treat it as
        // the security mode the URI parser understands.
        if !tls.is_empty() {
            params.insert("security".to_string(), tls);
        }
    }
    params.insert("type".to_string(), network);
    if let Some(path) = path {
        params.insert("path".to_string(), path);
    }
    if let Some(host) = host {
        params.insert("host".to_string(), host);
    }
    if let Some(service_name) = service_name {
        params.insert("servicename".to_string(), service_name);
    }
    if !params.contains_key("sni") {
        if let Some(host) = string_field(&payload, "host") {
            params.insert("sni".to_string(), host);
        }
    }

    insert_uri_transport(&mut proxy, &params)?;
    insert_uri_tls(&mut proxy, &params, &address, "servername", false);
    Ok(Value::Object(proxy))
}

fn trojan_proxy(uri: &str) -> Result<Value, String> {
    let link = parse_link(uri)?;
    if link.userinfo.is_empty() {
        return Err("Trojan link is missing its password.".to_string());
    }
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("trojan"));
    proxy.insert("server".to_string(), json!(link.host));
    proxy.insert("port".to_string(), json!(link.port));
    proxy.insert("password".to_string(), json!(link.userinfo));
    proxy.insert("udp".to_string(), json!(true));
    let mut params = link.query;
    if !params.contains_key("security") {
        params.insert("security".to_string(), "tls".to_string());
    }
    if !params.contains_key("sni") {
        params.insert("sni".to_string(), link.host.clone());
    }
    insert_uri_transport(&mut proxy, &params)?;
    insert_uri_tls(&mut proxy, &params, &link.host, "sni", true);
    Ok(Value::Object(proxy))
}

fn shadowsocks_proxy(uri: &str) -> Result<Value, String> {
    let (_, rest) = uri
        .split_once("://")
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    let (rest, _) = rest.split_once('#').unwrap_or((rest, ""));
    let (authority, query_text) = rest.split_once('?').unwrap_or((rest, ""));
    let params = parse_query(query_text);
    let (method, password, host, port) =
        if let Some((userinfo, host_port)) = authority.rsplit_once('@') {
            let credentials = decode_base64(userinfo)
                .filter(|decoded| decoded.contains(':'))
                .unwrap_or_else(|| {
                    percent_decode_str(userinfo)
                        .decode_utf8_lossy()
                        .into_owned()
                });
            let (method, password) = credentials.split_once(':').ok_or_else(|| {
                "Shadowsocks link is missing its cipher and password.".to_string()
            })?;
            let (host, port) = split_host_port(host_port)?;
            (method.to_string(), password.to_string(), host, port)
        } else {
            let decoded = decode_base64(authority)
                .ok_or_else(|| "Shadowsocks link payload is not valid base64.".to_string())?;
            let (credentials, host_port) = decoded
                .rsplit_once('@')
                .ok_or_else(|| "Shadowsocks link is missing its server address.".to_string())?;
            let (method, password) = credentials.split_once(':').ok_or_else(|| {
                "Shadowsocks link is missing its cipher and password.".to_string()
            })?;
            let (host, port) = split_host_port(host_port)?;
            (method.to_string(), password.to_string(), host, port)
        };

    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("ss"));
    proxy.insert("server".to_string(), json!(host));
    proxy.insert("port".to_string(), json!(port));
    proxy.insert("cipher".to_string(), json!(method));
    proxy.insert("password".to_string(), json!(password));
    proxy.insert("udp".to_string(), json!(true));
    if let Some(plugin) = params.get("plugin").filter(|plugin| !plugin.is_empty()) {
        let (name, options) = plugin.split_once(';').unwrap_or((plugin, ""));
        let clash_plugin = match name {
            "obfs-local" | "simple-obfs" => "obfs",
            "v2ray-plugin" => "v2ray-plugin",
            _ => "",
        };
        if !clash_plugin.is_empty() {
            proxy.insert("plugin".to_string(), json!(clash_plugin));
            if let Some(options) = plugin_options(options) {
                proxy.insert("plugin-opts".to_string(), Value::Object(options));
            }
        }
    }
    Ok(Value::Object(proxy))
}

fn plugin_options(options: &str) -> Option<Map<String, Value>> {
    if options.trim().is_empty() {
        return None;
    }
    let mut values = HashMap::new();
    for part in options.split([';', '&']) {
        let part = part.trim();
        if part.eq_ignore_ascii_case("tls") {
            values.insert("tls".to_string(), "true".to_string());
            continue;
        }
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        values.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    if values.is_empty() {
        return None;
    }
    let mut map = Map::new();
    if let Some(mode) = values.get("mode").or_else(|| values.get("obfs")) {
        map.insert("mode".to_string(), json!(mode));
    }
    if let Some(host) = values
        .get("host")
        .or_else(|| values.get("obfs-host"))
        .or_else(|| values.get("host-header"))
    {
        map.insert("host".to_string(), json!(host));
    }
    if let Some(path) = values.get("path") {
        map.insert("path".to_string(), json!(path));
    }
    if values
        .get("tls")
        .is_some_and(|value| value == "true" || value == "1")
    {
        map.insert("tls".to_string(), json!(true));
    }
    Some(map)
}

fn hysteria2_proxy(uri: &str) -> Result<Value, String> {
    let link = parse_link(uri)?;
    if link.userinfo.is_empty() {
        return Err("Hysteria2 link is missing its password.".to_string());
    }
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("hysteria2"));
    proxy.insert("server".to_string(), json!(link.host));
    proxy.insert("port".to_string(), json!(link.port));
    proxy.insert("password".to_string(), json!(link.userinfo));
    proxy.insert("udp".to_string(), json!(true));
    if let Some(sni) = query(&link.query, "sni").or_else(|| query(&link.query, "peer")) {
        proxy.insert("sni".to_string(), json!(sni));
    } else {
        proxy.insert("sni".to_string(), json!(link.host));
    }
    if query_bool(
        &link.query,
        &["allowinsecure", "insecure", "skip-cert-verify"],
    ) {
        proxy.insert("skip-cert-verify".to_string(), json!(true));
    }
    if let Some(alpn) = query(&link.query, "alpn") {
        proxy.insert("alpn".to_string(), json!(alpn_list(alpn)));
    }
    if let Some(obfs) = query(&link.query, "obfs") {
        if obfs != "none" {
            proxy.insert("obfs".to_string(), json!(obfs));
            if let Some(password) = query(&link.query, "obfs-password") {
                proxy.insert("obfs-password".to_string(), json!(password));
            }
        }
    }
    if let Some(up) = query(&link.query, "upmbps") {
        proxy.insert("up".to_string(), json!(format!("{up} Mbps")));
    }
    if let Some(down) = query(&link.query, "downmbps") {
        proxy.insert("down".to_string(), json!(format!("{down} Mbps")));
    }
    Ok(Value::Object(proxy))
}

fn tuic_proxy(uri: &str) -> Result<Value, String> {
    let link = parse_link(uri)?;
    let (uuid, password) = link
        .userinfo
        .split_once(':')
        .ok_or_else(|| "TUIC link is missing its uuid and password.".to_string())?;
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("tuic"));
    proxy.insert("server".to_string(), json!(link.host));
    proxy.insert("port".to_string(), json!(link.port));
    proxy.insert("uuid".to_string(), json!(uuid));
    proxy.insert("password".to_string(), json!(password));
    proxy.insert("udp".to_string(), json!(true));
    if let Some(sni) = query(&link.query, "sni").or_else(|| query(&link.query, "peer")) {
        proxy.insert("sni".to_string(), json!(sni));
    } else {
        proxy.insert("sni".to_string(), json!(link.host));
    }
    if query_bool(
        &link.query,
        &["allowinsecure", "insecure", "skip-cert-verify"],
    ) {
        proxy.insert("skip-cert-verify".to_string(), json!(true));
    }
    if let Some(alpn) = query(&link.query, "alpn") {
        proxy.insert("alpn".to_string(), json!(alpn_list(alpn)));
    }
    if let Some(control) = query(&link.query, "congestion_control") {
        proxy.insert("congestion-controller".to_string(), json!(control));
    }
    if let Some(mode) = query(&link.query, "udp_relay_mode") {
        proxy.insert("udp-relay-mode".to_string(), json!(mode));
    }
    Ok(Value::Object(proxy))
}

fn anytls_proxy(uri: &str) -> Result<Value, String> {
    let link = parse_link(uri)?;
    if link.userinfo.is_empty() {
        return Err("AnyTLS link is missing its password.".to_string());
    }
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("anytls"));
    proxy.insert("server".to_string(), json!(link.host));
    proxy.insert("port".to_string(), json!(link.port));
    proxy.insert("password".to_string(), json!(link.userinfo));
    proxy.insert("udp".to_string(), json!(true));
    if let Some(sni) = query(&link.query, "sni").or_else(|| query(&link.query, "peer")) {
        proxy.insert("sni".to_string(), json!(sni));
    } else {
        proxy.insert("sni".to_string(), json!(link.host));
    }
    if query_bool(
        &link.query,
        &["allowinsecure", "insecure", "skip-cert-verify"],
    ) {
        proxy.insert("skip-cert-verify".to_string(), json!(true));
    }
    if let Some(alpn) = query(&link.query, "alpn") {
        proxy.insert("alpn".to_string(), json!(alpn_list(alpn)));
    }
    if let Some(fingerprint) = query(&link.query, "fp") {
        proxy.insert("client-fingerprint".to_string(), json!(fingerprint));
    }
    Ok(Value::Object(proxy))
}

fn socks_proxy(uri: &str) -> Result<Value, String> {
    let link = parse_link(uri)?;
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("socks5"));
    proxy.insert("server".to_string(), json!(link.host));
    proxy.insert("port".to_string(), json!(link.port));
    proxy.insert("udp".to_string(), json!(true));
    if !link.userinfo.is_empty() {
        let (username, password) = split_credentials(&link.userinfo);
        proxy.insert("username".to_string(), json!(username));
        proxy.insert("password".to_string(), json!(password));
    }
    Ok(Value::Object(proxy))
}

fn http_proxy(uri: &str) -> Result<Value, String> {
    let link = parse_link(uri)?;
    let mut proxy = Map::new();
    proxy.insert("name".to_string(), json!(""));
    proxy.insert("type".to_string(), json!("http"));
    proxy.insert("server".to_string(), json!(link.host));
    proxy.insert("port".to_string(), json!(link.port));
    if !link.userinfo.is_empty() {
        let (username, password) = split_credentials(&link.userinfo);
        proxy.insert("username".to_string(), json!(username));
        proxy.insert("password".to_string(), json!(password));
    }
    let secure = uri
        .split_once("://")
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
        || query(&link.query, "security").is_some_and(|value| value == "tls");
    if secure {
        proxy.insert("tls".to_string(), json!(true));
        proxy.insert("sni".to_string(), json!(link.host));
    }
    if query_bool(
        &link.query,
        &["allowinsecure", "insecure", "skip-cert-verify"],
    ) {
        proxy.insert("skip-cert-verify".to_string(), json!(true));
    }
    Ok(Value::Object(proxy))
}

fn insert_uri_transport(
    proxy: &mut Map<String, Value>,
    query: &HashMap<String, String>,
) -> Result<(), String> {
    let network = query
        .get("type")
        .or_else(|| query.get("network"))
        .map(String::as_str)
        .unwrap_or("tcp")
        .trim()
        .to_ascii_lowercase();
    match network.as_str() {
        "" | "tcp" | "raw" => {}
        "ws" | "websocket" => {
            proxy.insert("network".to_string(), json!("ws"));
            let mut options = Map::new();
            if let Some(path) = query.get("path").filter(|value| !value.is_empty()) {
                options.insert("path".to_string(), json!(path));
            }
            if let Some(host) = query.get("host").filter(|value| !value.is_empty()) {
                options.insert("headers".to_string(), json!({"Host": host}));
            }
            if !options.is_empty() {
                proxy.insert("ws-opts".to_string(), Value::Object(options));
            }
        }
        "grpc" => {
            proxy.insert("network".to_string(), json!("grpc"));
            let service = query
                .get("servicename")
                .or_else(|| query.get("path"))
                .map(String::as_str)
                .unwrap_or("");
            proxy.insert(
                "grpc-opts".to_string(),
                json!({"grpc-service-name": service}),
            );
        }
        "http" | "h2" => {
            proxy.insert("network".to_string(), json!("h2"));
            let mut options = Map::new();
            if let Some(path) = query.get("path").filter(|value| !value.is_empty()) {
                options.insert("path".to_string(), json!(path));
            }
            if let Some(host) = query.get("host").filter(|value| !value.is_empty()) {
                options.insert("host".to_string(), json!([host]));
            }
            if !options.is_empty() {
                proxy.insert("h2-opts".to_string(), Value::Object(options));
            }
        }
        other => return Err(format!("The {other} transport is not supported by mihomo.")),
    }
    Ok(())
}

fn insert_uri_tls(
    proxy: &mut Map<String, Value>,
    query: &HashMap<String, String>,
    host: &str,
    sni_key: &str,
    default_on: bool,
) {
    let security = query
        .get("security")
        .map(String::as_str)
        .unwrap_or(if default_on { "tls" } else { "none" });
    if security != "tls" && security != "reality" {
        return;
    }
    proxy.insert("tls".to_string(), json!(true));
    let server_name = query
        .get("sni")
        .or_else(|| query.get("peer"))
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(host);
    proxy.insert(sni_key.to_string(), json!(server_name));
    if query_bool(query, &["allowinsecure", "insecure", "skip-cert-verify"]) {
        proxy.insert("skip-cert-verify".to_string(), json!(true));
    }
    if let Some(alpn) = query.get("alpn").filter(|value| !value.is_empty()) {
        proxy.insert("alpn".to_string(), json!(alpn_list(alpn)));
    }
    if let Some(fingerprint) = query.get("fp").filter(|value| !value.is_empty()) {
        proxy.insert("client-fingerprint".to_string(), json!(fingerprint));
    }
    if security == "reality" {
        let mut reality = Map::new();
        if let Some(public_key) = query.get("pbk").filter(|value| !value.is_empty()) {
            reality.insert("public-key".to_string(), json!(public_key));
        }
        if let Some(short_id) = query.get("sid").filter(|value| !value.is_empty()) {
            reality.insert("short-id".to_string(), json!(short_id));
        }
        if !reality.is_empty() {
            proxy.insert("reality-opts".to_string(), Value::Object(reality));
            proxy
                .entry("client-fingerprint".to_string())
                .or_insert_with(|| json!("chrome"));
        }
    }
}

fn alpn_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn split_credentials(userinfo: &str) -> (String, String) {
    let decoded = if userinfo.contains(':') {
        userinfo.to_string()
    } else {
        decode_base64(userinfo).unwrap_or_else(|| userinfo.to_string())
    };
    let (user, pass) = decoded.split_once(':').unwrap_or((decoded.as_str(), ""));
    (user.to_string(), pass.to_string())
}

fn decode_base64(value: &str) -> Option<String> {
    let trimmed = value.trim();
    for engine in [
        &base64::engine::general_purpose::STANDARD,
        &base64::engine::general_purpose::URL_SAFE,
        &base64::engine::general_purpose::STANDARD_NO_PAD,
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ] {
        if let Ok(bytes) = engine.decode(trimmed) {
            if let Ok(text) = String::from_utf8(bytes) {
                return Some(text);
            }
        }
    }
    None
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    match value.get(key)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn json_port(value: Option<&Value>) -> Option<u16> {
    match value? {
        Value::Number(number) => number.as_u64().and_then(|port| u16::try_from(port).ok()),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

/// Protocols mihomo can dial through the generated Clash proxies.
fn is_mihomo_protocol(protocol: &str) -> bool {
    matches!(
        protocol,
        "vless"
            | "vmess"
            | "trojan"
            | "ss"
            | "shadowsocks"
            | "socks"
            | "socks5"
            | "http"
            | "https"
            | "hysteria2"
            | "hy2"
            | "tuic"
            | "anytls"
    )
}

fn node_key(protocol: &str, name: &str, address: &str) -> String {
    let node = SubscriptionNode {
        name: name.to_string(),
        protocol: protocol.to_string(),
        transport: String::new(),
        tls: String::new(),
        address: address.to_string(),
    };
    subscription_node_key(&node)
}

fn yaml_candidates(payload: &str) -> Vec<NodeCandidate> {
    let Ok(document) = serde_yaml::from_str::<serde_yaml::Value>(payload) else {
        return Vec::new();
    };
    let Some(proxies) = document
        .get("proxies")
        .and_then(serde_yaml::Value::as_sequence)
    else {
        return Vec::new();
    };
    proxies.iter().filter_map(yaml_candidate).collect()
}

fn yaml_candidate(proxy: &serde_yaml::Value) -> Option<NodeCandidate> {
    let map = proxy.as_mapping()?;
    let original_protocol = yaml_str(map, "type")?;
    let protocol = original_protocol.to_ascii_lowercase();
    if !is_mihomo_protocol(&protocol) {
        return None;
    }
    let name = yaml_str(map, "name").unwrap_or("Unknown").to_string();
    let address = yaml_str(map, "server").unwrap_or("-").to_string();
    if address == "-" {
        return None;
    }
    // Require a valid port so a malformed entry never reaches mihomo.
    yaml_port(map)?;
    let key = node_key(original_protocol, &name, &address);
    let value = serde_json::to_value(proxy).ok()?;
    if !value.is_object() {
        return None;
    }
    // Clash accepts `ss`/`socks5` directly; normalize the long forms a few
    // providers still write.
    let mut value = value;
    match protocol.as_str() {
        "shadowsocks" => value["type"] = json!("ss"),
        "socks" => value["type"] = json!("socks5"),
        _ => {}
    }
    Some(NodeCandidate {
        key,
        name,
        proxy: value,
    })
}

/// Selects the node a temporary mihomo test core should run while converting
/// only that proxy. `collect_candidates` materializes every node in the
/// subscription, which is a large allocation when all nodes are tested in
/// parallel.
fn select_test_candidate(
    payload: &str,
    selected_node_key: Option<&str>,
) -> Result<NodeCandidate, String> {
    if let Ok(value) = serde_json::from_str::<Value>(payload) {
        let mut candidates = json_candidates(&value);
        if candidates.is_empty() {
            return Err("The subscription has no nodes that mihomo can run.".to_string());
        }
        return match selected_node_key {
            Some(key) => candidates
                .into_iter()
                .find(|candidate| candidate.key == key)
                .ok_or_else(|| "The selected node cannot be run by mihomo.".to_string()),
            None => Ok(candidates.swap_remove(0)),
        };
    }

    let mut saw_supported = false;
    for line in payload.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        let Some(display) = parse_proxy_uri(line) else {
            continue;
        };
        if !is_mihomo_protocol(&display.protocol.to_ascii_lowercase()) {
            continue;
        }
        saw_supported = true;
        let key = subscription_node_key(&display);
        if selected_node_key.is_some_and(|wanted| wanted != key) {
            continue;
        }
        if let Some(candidate) = uri_candidate(line) {
            return Ok(candidate);
        }
    }

    if let Ok(document) = serde_yaml::from_str::<serde_yaml::Value>(payload) {
        if let Some(proxies) = document
            .get("proxies")
            .and_then(serde_yaml::Value::as_sequence)
        {
            for proxy in proxies {
                let Some(key) = yaml_candidate_key(proxy) else {
                    continue;
                };
                saw_supported = true;
                if selected_node_key.is_some_and(|wanted| wanted != key) {
                    continue;
                }
                if let Some(candidate) = yaml_candidate(proxy) {
                    return Ok(candidate);
                }
            }
        }
    }

    if saw_supported && selected_node_key.is_some() {
        Err("The selected node cannot be run by mihomo.".to_string())
    } else {
        Err("The subscription has no nodes that mihomo can run.".to_string())
    }
}

fn yaml_candidate_key(proxy: &serde_yaml::Value) -> Option<String> {
    let map = proxy.as_mapping()?;
    let original_protocol = yaml_str(map, "type")?;
    if !is_mihomo_protocol(&original_protocol.to_ascii_lowercase()) {
        return None;
    }
    let name = yaml_str(map, "name").unwrap_or("Unknown");
    let address = yaml_str(map, "server").unwrap_or("-");
    if address == "-" {
        return None;
    }
    yaml_port(map)?;
    Some(node_key(original_protocol, name, address))
}

fn yaml_str<'a>(map: &'a serde_yaml::Mapping, key: &str) -> Option<&'a str> {
    map.get(serde_yaml::Value::String(key.to_string()))
        .and_then(serde_yaml::Value::as_str)
}

fn yaml_port(map: &serde_yaml::Mapping) -> Option<u16> {
    let value = map.get(serde_yaml::Value::String("port".to_string()))?;
    match value {
        serde_yaml::Value::Number(number) => {
            number.as_u64().and_then(|port| u16::try_from(port).ok())
        }
        serde_yaml::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription_manager::parse_subscription_nodes;

    const NODES: &str = "\
vless://11111111-1111-1111-1111-111111111111@a.example:443?security=reality&pbk=public-key&sid=abcd&sni=a.example&type=grpc&serviceName=svc#Node A
trojan://secret@b.example:8443?type=ws&path=%2Fws&sni=b.example#Node B
hysteria2://pass@c.example:443?obfs=salamander&obfs-password=obfs-pass#Node C
ss://YWVzLTEyOC1nY206cGFzcw==@d.example:8388#Node D
";

    fn tags(config: &Value) -> Vec<String> {
        config["proxies"]
            .as_array()
            .expect("proxies")
            .iter()
            .map(|proxy| {
                proxy["name"]
                    .as_str()
                    .expect("every proxy has a name")
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn every_supported_uri_becomes_a_clash_proxy() {
        let vless = proxy_from_uri(NODES.lines().next().unwrap()).unwrap();
        assert_eq!(vless["type"], "vless");
        assert_eq!(vless["server"], "a.example");
        assert_eq!(vless["port"], 443);
        assert_eq!(vless["uuid"], "11111111-1111-1111-1111-111111111111");
        assert_eq!(vless["servername"], "a.example");
        assert_eq!(vless["reality-opts"]["public-key"], "public-key");
        assert_eq!(vless["reality-opts"]["short-id"], "abcd");
        assert_eq!(vless["client-fingerprint"], "chrome");
        assert_eq!(vless["network"], "grpc");
        assert_eq!(vless["grpc-opts"]["grpc-service-name"], "svc");

        let trojan = proxy_from_uri(NODES.lines().nth(1).unwrap()).unwrap();
        assert_eq!(trojan["type"], "trojan");
        assert_eq!(trojan["password"], "secret");
        assert_eq!(trojan["sni"], "b.example");
        assert_eq!(trojan["network"], "ws");
        assert_eq!(trojan["ws-opts"]["path"], "/ws");

        let hysteria2 = proxy_from_uri(NODES.lines().nth(2).unwrap()).unwrap();
        assert_eq!(hysteria2["type"], "hysteria2");
        assert_eq!(hysteria2["password"], "pass");
        assert_eq!(hysteria2["obfs"], "salamander");
        assert_eq!(hysteria2["obfs-password"], "obfs-pass");

        let shadowsocks = proxy_from_uri(NODES.lines().nth(3).unwrap()).unwrap();
        assert_eq!(shadowsocks["type"], "ss");
        assert_eq!(shadowsocks["cipher"], "aes-128-gcm");
        assert_eq!(shadowsocks["password"], "pass");
    }

    #[test]
    fn the_selected_node_is_first_in_the_select_group() {
        let settings = MihomoSettings::default();
        let nodes = parse_subscription_nodes(NODES);
        let selected = subscription_node_key(&nodes[1]);
        let prepared =
            prepare_with_settings(NODES, Some(&selected), 2080, None, Some(9090), &settings)
                .expect("the subscription must build");

        assert_eq!(prepared.mixed_port, 2080);
        assert_eq!(prepared.node_name.as_deref(), Some("Node B"));
        assert_eq!(
            tags(&prepared.config),
            [
                "cloak-node-0",
                "cloak-node-1",
                "cloak-node-2",
                "cloak-node-3"
            ]
        );
        let group = &prepared.config["proxy-groups"][0];
        assert_eq!(group["type"], "select");
        assert_eq!(group["proxies"][0], "cloak-node-1");
        assert_eq!(prepared.config["external-controller"], "127.0.0.1:9090");

        let hot = prepared.hot_switch.expect("manual switching is available");
        assert_eq!(hot.selector, "proxy");
        assert_eq!(hot.selected_tag, "cloak-node-1");
        assert_eq!(hot.nodes.len(), 4);
        assert_eq!(hot.nodes[1].key, selected);
    }

    #[test]
    fn a_node_mihomo_cannot_run_is_rejected_instead_of_silently_swapped() {
        let settings = MihomoSettings::default();
        let error =
            prepare_with_settings(NODES, Some("missing"), 2080, None, Some(9090), &settings)
                .expect_err("an unknown key must not start the wrong node");
        assert!(error.contains("cannot be run by mihomo"));
    }

    #[test]
    fn clash_yaml_proxies_are_passed_through() {
        let yaml = "\
proxies:
  - name: Node A
    type: vless
    server: a.example
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: ws
    tls: true
    servername: a.example
    ws-opts:
      path: /ws
";
        let settings = MihomoSettings::default();
        let prepared = prepare_with_settings(yaml, None, 2080, None, Some(9090), &settings)
            .expect("Clash YAML must build");
        assert_eq!(tags(&prepared.config), ["cloak-node-0"]);
        let proxy = &prepared.config["proxies"][0];
        assert_eq!(proxy["type"], "vless");
        assert_eq!(proxy["ws-opts"]["path"], "/ws");
        assert_eq!(
            prepared.config["proxy-groups"][0]["proxies"][0],
            "cloak-node-0"
        );
    }

    #[test]
    fn test_configs_skip_tun_routing_and_the_clash_api() {
        let settings = MihomoSettings::default();
        let prepared = prepare_for_test(NODES, None, 2099, &settings).expect("test config");

        assert_eq!(prepared.mixed_port, 2099);
        assert!(prepared.api_port.is_none());
        assert!(prepared.hot_switch.is_none());
        assert_eq!(tags(&prepared.config), ["proxy"]);
        assert!(prepared.config.get("tun").is_none());
        assert!(prepared.config.get("external-controller").is_none());
        assert_eq!(prepared.config["rules"][0], "MATCH,proxy");
    }

    #[test]
    fn test_config_selects_the_requested_node() {
        let settings = MihomoSettings::default();
        let nodes = parse_subscription_nodes(NODES);
        let selected = subscription_node_key(&nodes[2]);
        let prepared = prepare_for_test(NODES, Some(&selected), 2099, &settings)
            .expect("selected test config");

        assert_eq!(prepared.node_name.as_deref(), Some("Node C"));
        assert_eq!(prepared.config["proxies"][0]["type"], "hysteria2");
        assert_eq!(tags(&prepared.config), ["proxy"]);
    }

    #[test]
    fn direct_and_global_modes_end_on_the_matching_target() {
        let direct = MihomoSettings {
            routing_mode: "direct".to_string(),
            ..Default::default()
        };
        let prepared = prepare_with_settings(NODES, None, 2080, None, Some(9090), &direct).unwrap();
        assert_eq!(prepared.config["rules"][0], "MATCH,DIRECT");

        let global = MihomoSettings {
            routing_mode: "global".to_string(),
            ..Default::default()
        };
        let prepared = prepare_with_settings(NODES, None, 2080, None, Some(9090), &global).unwrap();
        assert_eq!(prepared.config["rules"][0], "MATCH,proxy");
    }

    #[test]
    fn custom_rules_are_converted_to_clash_rules() {
        let settings = MihomoSettings {
            custom_rules: "\
                example.com direct\n\
                10.0.0.0/8 block\n\
                1.1.1.1 proxy\n\
                ignored.invalid nowhere\n"
                .to_string(),
            ..Default::default()
        };
        let prepared = prepare_with_settings(NODES, None, 2080, None, None, &settings).unwrap();
        let rules = prepared.config["rules"].as_array().unwrap();
        assert!(rules
            .iter()
            .any(|rule| rule == "DOMAIN-SUFFIX,example.com,DIRECT"));
        assert!(rules
            .iter()
            .any(|rule| rule == "IP-CIDR,10.0.0.0/8,REJECT,no-resolve"));
        assert!(rules
            .iter()
            .any(|rule| rule == "IP-CIDR,1.1.1.1/32,proxy,no-resolve"));
    }

    #[test]
    fn lan_listener_carries_the_configured_port() {
        let settings = MihomoSettings::default();
        let prepared =
            prepare_with_settings(NODES, None, 2080, Some(2081), None, &settings).unwrap();
        assert_eq!(prepared.lan_port, Some(2081));
        let listener = &prepared.config["listeners"][0];
        assert_eq!(listener["listen"], "0.0.0.0");
        assert_eq!(listener["port"], 2081);
        assert_eq!(listener["type"], "mixed");
    }
}
