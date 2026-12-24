use serde_json::{json, Map, Value};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{
    geo_assets::geo_asset_directory,
    subscription_manager::{decode_subscription, parse_proxy_uri, subscription_node_key},
    xray_settings::{
        bypass_entries, outbound_rules, split_list, OutboundTarget, RuleMatcher, XraySettings,
        DEFAULT_FAKE_DNS_IPV6_POOL, TUN_IPV6_GATEWAY,
    },
};

#[derive(Clone, Debug, PartialEq)]
pub struct PreparedConfig {
    pub config: Value,
    pub socks_port: Option<u16>,
    pub http_port: Option<u16>,
    /// Ports of the optional LAN inbounds, which sit next to the loopback ones
    /// so local clients never need the LAN credentials.
    pub lan_socks_port: Option<u16>,
    pub lan_http_port: Option<u16>,
    pub node_name: Option<String>,
    /// Loopback port of the Xray API inbound, when the config exposes one.
    /// Traffic statistics and live node switching both go through it.
    pub api_port: Option<u16>,
    /// Present when the config carries every subscription node behind a
    /// balancer, so switching nodes only has to override that balancer.
    pub hot_switch: Option<HotSwitch>,
    /// Interface and DNS address the app should install as the system resolver
    /// for FakeDNS. Present only when the app also installed the managed DNS
    /// configuration, which never falls back to the system resolver.
    pub fake_dns_takeover: Option<(String, String)>,
}

/// Runtime information needed to move the running core to another node.
#[derive(Clone, Debug, PartialEq)]
pub struct HotSwitch {
    /// Loopback port of the Xray API inbound used to apply the switch.
    pub api_port: u16,
    pub balancer: String,
    /// Tag the balancer is currently overridden to.
    pub selected_tag: String,
    pub nodes: Vec<HotNode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HotNode {
    pub key: String,
    pub name: Option<String>,
    pub tag: String,
}

/// Prefix for the per-node outbounds; the balancer's selector matches it.
pub const HOT_NODE_TAG_PREFIX: &str = "cloak-node-";
pub const HOT_SWITCH_BALANCER: &str = "cloak-balancer";
/// Freedom outbound that splits the TLS ClientHello when fragmenting is on.
const FRAGMENT_TAG: &str = "cloak-fragment";
/// Outbound protocols that can be dialed through the fragment outbound.
const PROXY_PROTOCOLS: &[&str] = &["vless", "vmess", "trojan", "shadowsocks", "socks", "http"];

/// Builds a runnable Xray config from a stored subscription payload using the
/// default settings. Kept for tests; the app always supplies stored settings.
///
/// Full Xray JSON configs are passed through untouched (local inbounds are
/// added only when the config has none). Base64 / plain proxy URI lists are
/// converted into a single outbound for the selected node.
#[cfg(test)]
pub fn prepare(
    raw_subscription: &str,
    selected_node_key: Option<&str>,
    socks_port: u16,
    http_port: u16,
) -> Result<PreparedConfig, String> {
    prepare_with_settings(
        raw_subscription,
        selected_node_key,
        socks_port,
        http_port,
        None,
        None,
        &XraySettings::default(),
    )
}

/// Builds a runnable Xray config using the options configured in Settings.
///
/// `api_port` enables hot node switching: every node in the subscription gets
/// an outbound behind a balancer, and the API inbound lets the caller override
/// that balancer instead of restarting the core.
pub fn prepare_with_settings(
    raw_subscription: &str,
    selected_node_key: Option<&str>,
    socks_port: u16,
    http_port: u16,
    lan_ports: Option<(u16, u16)>,
    api_port: Option<u16>,
    settings: &XraySettings,
) -> Result<PreparedConfig, String> {
    let payload = decode_subscription(raw_subscription);

    if let Ok(value) = serde_json::from_str::<Value>(&payload) {
        if is_xray_config(&value) {
            return prepare_from_config(
                value, socks_port, http_port, lan_ports, api_port, settings,
            );
        }
    }

    let uri = select_proxy_uri(&payload, selected_node_key)?;
    let (mut selected_outbound, node_name) = outbound_from_uri(&uri)?;
    apply_mux(&mut selected_outbound, settings);

    let (outbounds, hot_switch, node_name) = match api_port {
        Some(api_port) => {
            let (outbounds, nodes) = node_outbounds(&payload, settings);
            // A selected node Xray refuses to build must not keep the core
            // down, so the first runnable node is used instead. The caller
            // reads `hot_switch.selected_tag` back to learn which node that
            // was; it must not keep assuming the requested key is running.
            let selected = selected_node_key
                .and_then(|key| nodes.iter().find(|node| node.key == key))
                .or_else(|| nodes.first())
                .ok_or_else(|| {
                    "The subscription has no nodes that Xray-core can run.".to_string()
                })?;
            let selected_tag = selected.tag.clone();
            let node_name = selected.name.clone().or(node_name);
            // The balancer is always overridable through the API, so the
            // Proxies page and the app-level failover monitor can move the
            // running core without restarting it.
            let hot_switch = Some(HotSwitch {
                api_port,
                balancer: HOT_SWITCH_BALANCER.to_string(),
                selected_tag,
                nodes,
            });
            (outbounds, hot_switch, node_name)
        }
        None => (vec![selected_outbound], None, node_name),
    };

    Ok(PreparedConfig {
        config: base_config(
            outbounds,
            socks_port,
            http_port,
            lan_ports,
            managed_geo_routing(settings, api_port.is_some()),
            settings,
            api_port,
        ),
        socks_port: Some(socks_port),
        http_port: Some(http_port),
        lan_socks_port: lan_ports.map(|ports| ports.0),
        lan_http_port: lan_ports.map(|ports| ports.1),
        node_name,
        api_port,
        hot_switch,
        fake_dns_takeover: fake_dns_takeover(settings),
    })
}

/// Builds a config for a temporary test core.
///
/// Unlike [`prepare`], every inbound is rebound to a local ephemeral port. This
/// lets a test instance run next to the main core (or another test) even when
/// the subscription ships a full Xray config with fixed inbound ports.
#[cfg(test)]
pub fn prepare_for_test(
    raw_subscription: &str,
    selected_node_key: Option<&str>,
    socks_port: u16,
    http_port: u16,
    settings: &XraySettings,
) -> Result<PreparedConfig, String> {
    prepare_for_test_with_interface(
        raw_subscription,
        selected_node_key,
        socks_port,
        http_port,
        settings,
        false,
    )
}

/// Like [`prepare_for_test`], optionally binding the test core's dial to the
/// physical interface so a running TUN does not capture it.
pub fn prepare_for_test_with_interface(
    raw_subscription: &str,
    selected_node_key: Option<&str>,
    socks_port: u16,
    http_port: u16,
    settings: &XraySettings,
    bind_interface: bool,
) -> Result<PreparedConfig, String> {
    let payload = decode_subscription(raw_subscription);
    let mut prepared = if let Ok(value) = serde_json::from_str::<Value>(&payload) {
        if is_xray_config(&value) {
            prepare_test_config(value, socks_port, http_port, settings)?
        } else {
            prepare_test_uri(&payload, selected_node_key, socks_port, http_port, settings)?
        }
    } else {
        prepare_test_uri(&payload, selected_node_key, socks_port, http_port, settings)?
    };
    if bind_interface {
        bind_test_outbounds(&mut prepared.config);
        if fake_dns_active(settings) {
            // A running FakeDNS takeover would otherwise hand this core a
            // fake address for its own node; resolve the node through the real
            // system upstream before the core starts.
            resolve_test_outbound_addresses(&mut prepared.config, settings);
        }
    }
    Ok(prepared)
}

/// Builds a test core from a node-link subscription list.
fn prepare_test_uri(
    payload: &str,
    selected_node_key: Option<&str>,
    socks_port: u16,
    http_port: u16,
    settings: &XraySettings,
) -> Result<PreparedConfig, String> {
    // Test cores only probe latency/throughput, so they skip the geo routing
    // used by a real node. That avoids loading the geo databases in every
    // temporary core (up to 30 at once). The transport options stay, because
    // they decide whether the node carries traffic in the real core at all.
    let settings = test_settings(settings);
    let uri = select_proxy_uri(payload, selected_node_key)?;
    let (mut outbound, node_name) = outbound_from_uri(&uri)?;
    // A test core must not measure a node it cannot actually load, and it must
    // never silently substitute a different node for the requested one.
    if outbound_is_unbuildable(&outbound) {
        return Err("The selected node cannot be run by Xray-core.".to_string());
    }
    apply_mux(&mut outbound, &settings);
    let config = base_config(
        vec![outbound],
        socks_port,
        http_port,
        None,
        json!({"domainStrategy": "AsIs", "rules": []}),
        &settings,
        None,
    );
    Ok(PreparedConfig {
        config,
        socks_port: Some(socks_port),
        http_port: Some(http_port),
        lan_socks_port: None,
        lan_http_port: None,
        node_name,
        api_port: None,
        hot_switch: None,
        fake_dns_takeover: None,
    })
}

/// The settings a temporary core runs with.
///
/// Mux, fragmentation and sniffing are kept: a node that cannot work with the
/// user's transport options must test as failing instead of looking healthy
/// while the running core gets every connection reset.
///
/// DNS and TUN are dropped because they would make a test core depend on the
/// geo databases (which up to 30 temporary cores would then load at once) and
/// on privileges it must not need.
fn test_settings(settings: &XraySettings) -> XraySettings {
    XraySettings {
        local_dns: String::new(),
        remote_dns: String::new(),
        fake_dns_enabled: false,
        dns_use_system_hosts: false,
        bypass_list: String::new(),
        bypass_cn: false,
        bypass_private: false,
        tun_enabled: false,
        ..settings.clone()
    }
}

/// Binds a temporary core's proxy outbounds to the physical interface.
///
/// While the main core runs with TUN, its default routes capture every process
/// on the machine, including a temporary test core's connection to its node.
/// That dial would enter the main TUN instead of reaching the node directly,
/// which makes every latency/speed test fail until the main core is stopped.
/// `sockopt.interface` forces the test core's outbound sockets out the physical
/// NIC, mirroring the main core's `autoOutboundsInterface`.
fn bind_test_outbounds(config: &mut Value) {
    let Some(interface) = default_outbound_interface() else {
        return;
    };
    let Some(outbounds) = config.get_mut("outbounds").and_then(Value::as_array_mut) else {
        return;
    };
    for outbound in outbounds {
        let Some(object) = outbound.as_object_mut() else {
            continue;
        };
        let protocol = object
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !PROXY_PROTOCOLS.contains(&protocol)
            && object.get("tag").and_then(Value::as_str) != Some(FRAGMENT_TAG)
        {
            // The fragment outbound performs the real dial when dialerProxy is
            // in use, so it needs the binding as well.
            continue;
        }
        // A subscription-provided interface always wins.
        let stream = object
            .entry("streamSettings".to_string())
            .or_insert_with(|| json!({}));
        let Some(stream) = stream.as_object_mut() else {
            continue;
        };
        let sockopt = stream
            .entry("sockopt".to_string())
            .or_insert_with(|| json!({}));
        let Some(sockopt) = sockopt.as_object_mut() else {
            continue;
        };
        if !sockopt.contains_key("interface") {
            sockopt.insert("interface".to_string(), json!(interface));
        }
    }
}

/// Replaces test-outbound hostnames with addresses resolved through the real
/// system upstream.
///
/// When FakeDNS is active the system resolver is taken over; a temporary core
/// that resolves its own node through it can receive a synthetic address and
/// then dial something that only exists inside the main TUN. Querying the
/// upstream the system would have used, directly over UDP, bypasses resolved
/// and FakeDNS. TLS/Reality server names are untouched, so certificate
/// verification still uses the hostname.
fn resolve_test_outbound_addresses(config: &mut Value, settings: &XraySettings) {
    let Some(upstream) = system_resolver_address(settings) else {
        return;
    };
    // A public upstream would itself be captured by the running TUN; leave the
    // hostname to the main core's scoped DNS in that case.
    if !upstream_is_direct(&upstream) {
        return;
    }
    let Some(outbounds) = config.get_mut("outbounds").and_then(Value::as_array_mut) else {
        return;
    };
    for outbound in outbounds {
        let Some(object) = outbound.as_object_mut() else {
            continue;
        };
        let protocol = object
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !PROXY_PROTOCOLS.contains(&protocol) {
            continue;
        }
        let Some(outbound_settings) = object.get_mut("settings").and_then(Value::as_object_mut)
        else {
            continue;
        };
        if let Some(address) = outbound_settings.get_mut("address") {
            resolve_address(address, &upstream);
        }
        for key in ["vnext", "servers"] {
            let Some(entries) = outbound_settings.get_mut(key).and_then(Value::as_array_mut) else {
                continue;
            };
            for entry in entries {
                if let Some(address) = entry.get_mut("address") {
                    resolve_address(address, &upstream);
                }
            }
        }
    }
}

fn resolve_address(address: &mut Value, upstream: &str) {
    let Some(host) = address.as_str() else {
        return;
    };
    if host.parse::<IpAddr>().is_ok() {
        return;
    }
    if let Some(ip) = resolve_host(host, upstream) {
        *address = json!(ip.to_string());
    }
}

fn upstream_is_direct(upstream: &str) -> bool {
    match upstream.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => {
            address.is_private() || address.is_loopback() || address.is_link_local()
        }
        Ok(IpAddr::V6(address)) => {
            address.is_loopback()
                || address.is_unicast_link_local()
                || (address.octets()[0] & 0xfe) == 0xfc
        }
        Err(_) => false,
    }
}

fn resolve_host(host: &str, upstream: &str) -> Option<IpAddr> {
    let upstream: IpAddr = upstream.parse().ok()?;
    dns_query(host, 1, upstream).or_else(|| dns_query(host, 28, upstream))
}

/// Minimal DNS A/AAAA query, used only to resolve a test node before the test
/// core starts.
fn dns_query(host: &str, qtype: u16, upstream: IpAddr) -> Option<IpAddr> {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.subsec_nanos() as u16)
        .unwrap_or(0x5a5a);
    let mut packet = Vec::with_capacity(32 + host.len());
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&[0x01, 0x00]); // recursion desired
    packet.extend_from_slice(&1u16.to_be_bytes()); // questions
    packet.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // answers / authority / additional
    for label in host.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&qtype.to_be_bytes());
    packet.extend_from_slice(&1u16.to_be_bytes()); // class IN

    let bind: SocketAddr = if upstream.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    let socket = UdpSocket::bind(bind).ok()?;
    socket.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    socket.connect(SocketAddr::new(upstream, 53)).ok()?;
    socket.send(&packet).ok()?;
    let mut response = [0u8; 1500];
    let length = socket.recv(&mut response).ok()?;
    parse_dns_response(&response[..length], id, qtype)
}

fn parse_dns_response(response: &[u8], id: u16, qtype: u16) -> Option<IpAddr> {
    if response.len() < 12 {
        return None;
    }
    if u16::from_be_bytes([response[0], response[1]]) != id {
        return None;
    }
    let flags = u16::from_be_bytes([response[2], response[3]]);
    // Non-zero RCODE or a truncated reply is not usable.
    if flags & 0x000f != 0 || flags & 0x0200 != 0 {
        return None;
    }
    let questions = u16::from_be_bytes([response[4], response[5]]);
    let answers = u16::from_be_bytes([response[6], response[7]]);
    let mut offset = 12usize;
    for _ in 0..questions {
        offset = skip_dns_name(response, offset)?;
        offset = offset.checked_add(4)?; // type + class
        if offset > response.len() {
            return None;
        }
    }
    for _ in 0..answers {
        offset = skip_dns_name(response, offset)?;
        if offset + 10 > response.len() {
            return None;
        }
        let record_type = u16::from_be_bytes([response[offset], response[offset + 1]]);
        let class = u16::from_be_bytes([response[offset + 2], response[offset + 3]]);
        let data_length = usize::from(u16::from_be_bytes([
            response[offset + 8],
            response[offset + 9],
        ]));
        offset += 10;
        if offset + data_length > response.len() {
            return None;
        }
        if class == 1 && record_type == qtype {
            match qtype {
                1 if data_length == 4 => {
                    return Some(IpAddr::V4(Ipv4Addr::new(
                        response[offset],
                        response[offset + 1],
                        response[offset + 2],
                        response[offset + 3],
                    )));
                }
                28 if data_length == 16 => {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(&response[offset..offset + 16]);
                    return Some(IpAddr::V6(Ipv6Addr::from(octets)));
                }
                _ => {}
            }
        }
        offset += data_length;
    }
    None
}

fn skip_dns_name(message: &[u8], mut offset: usize) -> Option<usize> {
    loop {
        let length = *message.get(offset)?;
        if length == 0 {
            return Some(offset + 1);
        }
        if length & 0xc0 == 0xc0 {
            return Some(offset + 2);
        }
        if length & 0xc0 != 0 {
            return None;
        }
        offset = offset.checked_add(1 + usize::from(length))?;
        if offset > message.len() {
            return None;
        }
    }
}

/// Interface that carries the default route, used to keep a test core's own
/// dial out of the running core's TUN.
#[cfg(target_os = "linux")]
fn default_outbound_interface() -> Option<String> {
    let routes = std::fs::read_to_string("/proc/net/route").ok()?;
    default_outbound_interface_from(&routes)
}

#[cfg(target_os = "linux")]
fn default_outbound_interface_from(routes: &str) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    for line in routes.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let (Some(interface), Some(destination), Some(_gateway), Some(flags)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(flags) = u64::from_str_radix(flags, 16) else {
            continue;
        };
        // Skip RefCnt and Use to reach the metric; Mask follows it.
        let (Some(_ref_count), Some(_use), Some(metric), Some(mask)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(metric) = metric.parse::<u64>() else {
            continue;
        };
        // RTF_UP = 0x1. A real default route has destination 0.0.0.0 and mask
        // 0.0.0.0. The TUN's split routes also start with destination 0 but
        // use /1 masks; treating them as defaults would bind the test core to
        // the very TUN it must bypass.
        if destination != "00000000" || mask != "00000000" || flags & 0x1 == 0 {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(best_metric, _)| metric < *best_metric)
        {
            best = Some((metric, interface.to_string()));
        }
    }
    best.map(|(_, interface)| interface)
}

#[cfg(not(target_os = "linux"))]
fn default_outbound_interface() -> Option<String> {
    None
}

fn is_xray_config(value: &Value) -> bool {
    value
        .get("outbounds")
        .and_then(Value::as_array)
        .is_some_and(|outbounds| {
            outbounds
                .iter()
                .any(|outbound| outbound.get("protocol").and_then(Value::as_str).is_some())
        })
}

/// Rewrites legacy Xray outbounds that still use `settings.vnext` into the
/// flat `settings` shape required since Xray 26.12.
///
/// Does not affect outbounds built from proxy links (those are emitted flat
/// directly); it keeps stored full-config subscriptions loadable.
fn migrate_legacy_vnext_outbounds(value: &mut Value) {
    let Some(outbounds) = value.get_mut("outbounds").and_then(Value::as_array_mut) else {
        return;
    };
    for outbound in outbounds {
        migrate_legacy_vnext_outbound(outbound);
    }
}

fn migrate_legacy_vnext_outbound(outbound: &mut Value) {
    let Some(object) = outbound.as_object_mut() else {
        return;
    };
    let is_vless = object.get("protocol").and_then(Value::as_str) == Some("vless");
    let protocol_ok = matches!(
        object.get("protocol").and_then(Value::as_str),
        Some("vless" | "vmess")
    );
    if !protocol_ok {
        return;
    }
    let Some(settings) = object.get_mut("settings").and_then(Value::as_object_mut) else {
        return;
    };
    if settings.contains_key("address") {
        return;
    }
    let Some(vnext) = settings.get("vnext").and_then(Value::as_array) else {
        return;
    };
    // Only one server with one user can be represented by the flat shape;
    // anything fancier would silently drop endpoints, so leave it untouched.
    let [server] = vnext.as_slice() else {
        return;
    };
    let Some(server) = server.as_object() else {
        return;
    };
    let (Some(address), Some(port)) = (server.get("address"), server.get("port")) else {
        return;
    };
    let Some(users) = server.get("users").and_then(Value::as_array) else {
        return;
    };
    let [user] = users.as_slice() else {
        return;
    };
    let Some(user) = user.as_object() else {
        return;
    };
    let mut flat = Map::new();
    flat.insert("address".to_string(), address.clone());
    flat.insert("port".to_string(), port.clone());
    for (key, value) in user {
        flat.insert(key.clone(), value.clone());
    }
    if is_vless && !flat.contains_key("encryption") {
        flat.insert("encryption".to_string(), json!("none"));
    }
    *settings = flat;
}

fn prepare_from_config(
    mut value: Value,
    socks_port: u16,
    http_port: u16,
    lan_ports: Option<(u16, u16)>,
    api_port: Option<u16>,
    settings: &XraySettings,
) -> Result<PreparedConfig, String> {
    migrate_legacy_vnext_outbounds(&mut value);
    let object = value
        .as_object_mut()
        .ok_or_else(|| "The Xray config must be a JSON object.".to_string())?;

    // A full subscription config keeps its own routing and outbounds, but the
    // application-wide log level is still ours to apply.
    let log = object.entry("log".to_string()).or_insert_with(|| json!({}));
    if let Some(log) = log.as_object_mut() {
        log.insert("loglevel".to_string(), json!(settings.log_level));
    }

    let has_inbounds = object
        .get("inbounds")
        .and_then(Value::as_array)
        .is_some_and(|inbounds| !inbounds.is_empty());

    let (socks_port, http_port) = if has_inbounds {
        let socks_port = inbound_port(object, "socks");
        let http_port = inbound_port(object, "http");
        if let Some(ports) = lan_ports {
            // The subscription's own inbounds stay untouched; the LAN pair is
            // added next to them so its credentials never affect local apps.
            if let Some(inbounds) = object.get_mut("inbounds").and_then(Value::as_array_mut) {
                inbounds.extend(lan_inbounds(ports, settings));
            }
        }
        (socks_port, http_port)
    } else {
        object.insert(
            "inbounds".to_string(),
            local_inbounds(socks_port, http_port, lan_ports, settings),
        );
        (Some(socks_port), Some(http_port))
    };

    // A full config's routing is the subscription's business, but TUN, mux and
    // fragmentation are app-wide switches the user expects to work for every
    // subscription. They are added without replacing anything the config
    // already defines.
    //
    // The app only takes over the system resolver when it also installs the
    // managed DNS configuration. A subscription's own DNS section may use
    // `localhost`, which would query itself once the takeover is active.
    let dns_takeover = if settings.tun_enabled && object.get("dns").is_none() {
        fake_dns_takeover(settings)
    } else {
        None
    };
    if settings.tun_enabled {
        add_tun_to_config(object, settings);
    }
    if settings.mux_enabled {
        if let Some(outbounds) = object.get_mut("outbounds").and_then(Value::as_array_mut) {
            for outbound in outbounds.iter_mut() {
                let unlocked = outbound.as_object().is_some_and(|outbound| {
                    let protocol = outbound
                        .get("protocol")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    PROXY_PROTOCOLS.contains(&protocol) && !outbound.contains_key("mux")
                });
                if unlocked {
                    apply_mux(outbound, settings);
                }
            }
        }
    }
    if let Some(outbounds) = object.get_mut("outbounds").and_then(Value::as_array_mut) {
        apply_fragment(outbounds, settings);
        for outbound in outbounds.iter_mut() {
            apply_sockopt(outbound, settings);
        }
    }

    let api_port = api_port.filter(|port| add_stats_api(object, *port));

    let node_name = object
        .get("outbounds")
        .and_then(Value::as_array)
        .and_then(|outbounds| outbounds.first())
        .and_then(|outbound| outbound.get("tag"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    Ok(PreparedConfig {
        config: value,
        socks_port,
        http_port,
        lan_socks_port: lan_ports.map(|ports| ports.0),
        lan_http_port: lan_ports.map(|ports| ports.1),
        node_name,
        api_port,
        hot_switch: None,
        fake_dns_takeover: dns_takeover,
    })
}

/// Adds the TUN inbound to a subscription-provided config.
///
/// Only plumbing specific to TUN is added: the inbound, the DNS outbound, the
/// rule that sends port 53 into the built-in DNS server, and—when the config
/// has no DNS section of its own—the managed DNS/FakeDNS configuration. The
/// subscription's routing rules stay untouched.
fn add_tun_to_config(object: &mut Map<String, Value>, settings: &XraySettings) {
    let tag = if let Some(inbounds) = object.get_mut("inbounds").and_then(Value::as_array_mut) {
        let existing = inbounds
            .iter()
            .find(|inbound| inbound.get("protocol").and_then(Value::as_str) == Some("tun"))
            .and_then(|inbound| inbound.get("tag"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        match existing {
            Some(tag) => Some(tag),
            None => {
                inbounds.push(tun_inbound(settings));
                Some("cloak-tun-in".to_string())
            }
        }
    } else {
        None
    };
    let Some(tag) = tag else {
        return;
    };

    if let Some(outbounds) = object.get_mut("outbounds").and_then(Value::as_array_mut) {
        let has_dns_out = outbounds
            .iter()
            .any(|outbound| outbound.get("tag").and_then(Value::as_str) == Some("dns-out"));
        if !has_dns_out {
            outbounds.push(json!({"tag": "dns-out", "protocol": "dns"}));
        }
    }

    // A full subscription config normally relies on its first outbound as the
    // default. Traffic arriving through the new TUN inbound must still follow
    // the proxy outbound instead, so add a low-priority rule for it.
    let proxy_tag = object
        .get("outbounds")
        .and_then(Value::as_array)
        .and_then(|outbounds| {
            outbounds.iter().find_map(|outbound| {
                let object = outbound.as_object()?;
                let protocol = object.get("protocol").and_then(Value::as_str)?;
                if !PROXY_PROTOCOLS.contains(&protocol) {
                    return None;
                }
                object.get("tag").and_then(Value::as_str).map(str::to_owned)
            })
        });

    let routing = object
        .entry("routing".to_string())
        .or_insert_with(|| json!({}));
    if !routing.is_object() {
        *routing = json!({});
    }
    let rules = routing
        .as_object_mut()
        .expect("routing is an object")
        .entry("rules".to_string())
        .or_insert_with(|| json!([]));
    if let Some(rules) = rules.as_array_mut() {
        let already_routed = rules.iter().any(|rule| {
            rule.get("outboundTag").and_then(Value::as_str) == Some("dns-out")
                && rule.get("port").and_then(Value::as_u64) == Some(53)
        });
        if !already_routed {
            rules.insert(
                0,
                json!({
                    "type": "field",
                    "inboundTag": [tag.clone()],
                    "port": 53,
                    "outboundTag": "dns-out"
                }),
            );
        }
        if let Some(proxy_tag) = proxy_tag.as_deref() {
            let already_proxied = rules.iter().any(|rule| {
                rule.get("inboundTag")
                    .and_then(Value::as_array)
                    .is_some_and(|inbounds| {
                        inbounds
                            .iter()
                            .any(|inbound| inbound.as_str() == Some(tag.as_str()))
                    })
                    && rule.get("outboundTag").and_then(Value::as_str) == Some(proxy_tag)
            });
            if !already_proxied {
                rules.push(json!({
                    "type": "field",
                    "inboundTag": [tag],
                    "outboundTag": proxy_tag
                }));
            }
        }
    }

    // FakeDNS only works through the built-in DNS server, so the managed DNS
    // is only installed when the subscription did not bring its own.
    if object.get("dns").is_none() {
        let proxy_domains = object
            .get("outbounds")
            .and_then(Value::as_array)
            .map(|outbounds| outbound_server_domains(outbounds))
            .unwrap_or_default();
        if let Some(dns) = managed_dns(settings, &proxy_domains) {
            object.insert("dns".to_string(), dns);
        }
        if let Some(fake_dns) = fake_dns_config(settings) {
            object.insert("fakedns".to_string(), fake_dns);
        }
    }
}

/// Adds the loopback API inbound and the statistics collectors to a full
/// subscription config.
///
/// Returns `false` when the config already declares the `api` tag or section:
/// its services cannot be extended safely, so live statistics stay off for that
/// subscription instead of producing a config Xray refuses to load.
fn add_stats_api(object: &mut Map<String, Value>, api_port: u16) -> bool {
    if object.contains_key("api") {
        return false;
    }
    let tag_in_use = |values: Option<&Vec<Value>>| {
        values.is_some_and(|values| {
            values
                .iter()
                .any(|value| value.get("tag").and_then(Value::as_str) == Some("api"))
        })
    };
    if tag_in_use(object.get("inbounds").and_then(Value::as_array))
        || tag_in_use(object.get("outbounds").and_then(Value::as_array))
    {
        return false;
    }

    if let Some(inbounds) = object.get_mut("inbounds").and_then(Value::as_array_mut) {
        inbounds.push(api_inbound(api_port));
    }
    if let Some(outbounds) = object.get_mut("outbounds").and_then(Value::as_array_mut) {
        outbounds.push(json!({"tag": "api", "protocol": "freedom"}));
    }

    let routing = object
        .entry("routing".to_string())
        .or_insert_with(|| json!({}));
    if !routing.is_object() {
        *routing = json!({});
    }
    let rules = routing
        .as_object_mut()
        .expect("routing is an object")
        .entry("rules".to_string())
        .or_insert_with(|| json!([]));
    if let Some(rules) = rules.as_array_mut() {
        rules.insert(
            0,
            json!({"type": "field", "inboundTag": ["api"], "outboundTag": "api"}),
        );
    }

    object.insert(
        "api".to_string(),
        json!({
            "tag": "api",
            "services": ["HandlerService", "RoutingService", "StatsService"]
        }),
    );
    // The subscription may already tune levels or other policy sections, so
    // only the four counters are forced on instead of replacing the section.
    if object.get("stats").is_none() {
        object.insert("stats".to_string(), json!({}));
    }
    let policy = object
        .entry("policy".to_string())
        .or_insert_with(|| json!({}));
    if !policy.is_object() {
        *policy = json!({});
    }
    let system = policy
        .as_object_mut()
        .expect("policy is an object")
        .entry("system".to_string())
        .or_insert_with(|| json!({}));
    if !system.is_object() {
        *system = json!({});
    }
    if let Some(system) = system.as_object_mut() {
        for key in [
            "statsInboundUplink",
            "statsInboundDownlink",
            "statsOutboundUplink",
            "statsOutboundDownlink",
        ] {
            system.insert(key.to_string(), json!(true));
        }
    }
    true
}

/// The per-direction counters Xray only keeps when the policy asks for them.
fn stats_policy() -> Value {
    json!({
        "statsInboundUplink": true,
        "statsInboundDownlink": true,
        "statsOutboundUplink": true,
        "statsOutboundDownlink": true
    })
}

fn prepare_test_config(
    mut value: Value,
    socks_port: u16,
    http_port: u16,
    settings: &XraySettings,
) -> Result<PreparedConfig, String> {
    migrate_legacy_vnext_outbounds(&mut value);
    let object = value
        .as_object_mut()
        .ok_or_else(|| "The Xray config must be a JSON object.".to_string())?;

    let mut inbounds = object
        .get("inbounds")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut socks_ready = false;
    let mut http_ready = false;
    for inbound in inbounds.iter_mut() {
        let Some(inbound) = inbound.as_object_mut() else {
            continue;
        };
        let protocol = inbound
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if protocol == "socks" && !socks_ready {
            set_local_listener(inbound, socks_port);
            socks_ready = true;
        } else if protocol == "http" && !http_ready {
            set_local_listener(inbound, http_port);
            http_ready = true;
        } else if inbound.get("port").and_then(Value::as_u64).is_some() {
            if let Some(port) = ephemeral_port() {
                set_local_listener(inbound, port);
            }
        }
    }
    if !socks_ready {
        inbounds.push(socks_inbound(
            "cloak-socks-in",
            "127.0.0.1",
            socks_port,
            None,
        ));
    }
    if !http_ready {
        inbounds.push(http_inbound("cloak-http-in", "127.0.0.1", http_port, None));
    }
    object.insert("inbounds".to_string(), Value::Array(inbounds));

    // A full JSON subscription still has to fail the test when the user's mux,
    // fragment or sockopt options break the real connection, just like the
    // node-link test config does.
    if settings.mux_enabled {
        if let Some(outbounds) = object.get_mut("outbounds").and_then(Value::as_array_mut) {
            for outbound in outbounds.iter_mut() {
                let unlocked = outbound.as_object().is_some_and(|outbound| {
                    let protocol = outbound
                        .get("protocol")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    PROXY_PROTOCOLS.contains(&protocol) && !outbound.contains_key("mux")
                });
                if unlocked {
                    apply_mux(outbound, settings);
                }
            }
        }
    }
    if let Some(outbounds) = object.get_mut("outbounds").and_then(Value::as_array_mut) {
        apply_fragment(outbounds, settings);
        for outbound in outbounds.iter_mut() {
            apply_sockopt(outbound, settings);
        }
    }

    let node_name = object
        .get("outbounds")
        .and_then(Value::as_array)
        .and_then(|outbounds| outbounds.first())
        .and_then(|outbound| outbound.get("tag"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    Ok(PreparedConfig {
        config: value,
        socks_port: Some(socks_port),
        http_port: Some(http_port),
        lan_socks_port: None,
        lan_http_port: None,
        node_name,
        api_port: None,
        hot_switch: None,
        fake_dns_takeover: None,
    })
}

fn set_local_listener(inbound: &mut Map<String, Value>, port: u16) {
    inbound.insert("listen".to_string(), Value::String("127.0.0.1".to_string()));
    inbound.insert("port".to_string(), Value::from(port));
}

fn ephemeral_port() -> Option<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .ok()?
        .local_addr()
        .ok()
        .map(|address| address.port())
}

fn inbound_port(object: &Map<String, Value>, protocol: &str) -> Option<u16> {
    object
        .get("inbounds")
        .and_then(Value::as_array)?
        .iter()
        .find(|inbound| inbound.get("protocol").and_then(Value::as_str) == Some(protocol))?
        .get("port")?
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
}

fn local_inbounds(
    socks_port: u16,
    http_port: u16,
    lan_ports: Option<(u16, u16)>,
    settings: &XraySettings,
) -> Value {
    let mut inbounds = vec![
        with_sniffing(
            socks_inbound("cloak-socks-in", "127.0.0.1", socks_port, None),
            settings,
        ),
        with_sniffing(
            http_inbound("cloak-http-in", "127.0.0.1", http_port, None),
            settings,
        ),
    ];
    if let Some(ports) = lan_ports {
        inbounds.extend(lan_inbounds(ports, settings));
    }
    Value::Array(inbounds)
}

/// LAN inbounds listen on every interface and carry the optional credentials.
/// Keeping them separate from the loopback pair means the system proxy and the
/// app's own probes never have to authenticate.
fn lan_inbounds((socks_port, http_port): (u16, u16), settings: &XraySettings) -> Vec<Value> {
    let account = settings.lan_account();
    vec![
        with_sniffing(
            socks_inbound("cloak-socks-lan", "0.0.0.0", socks_port, account),
            settings,
        ),
        with_sniffing(
            http_inbound("cloak-http-lan", "0.0.0.0", http_port, account),
            settings,
        ),
    ]
}

/// Adds sniffing to a proxy inbound when it is enabled.
///
/// Sniffing lets Xray recover the hostname from an HTTP/TLS/QUIC handshake, so
/// apps that resolve names themselves still match the domain rules.
fn with_sniffing(mut inbound: Value, settings: &XraySettings) -> Value {
    if let Some(sniffing) = sniffing_config(settings, None) {
        inbound["sniffing"] = sniffing;
    }
    inbound
}

/// Builds the `sniffing` object for an inbound.
///
/// `required` keeps sniffing on for TUN when FakeDNS needs it even if the user
/// turned sniffing off, because without it a fake IP cannot be mapped back to
/// its domain.
fn sniffing_config(settings: &XraySettings, required: Option<&str>) -> Option<Value> {
    if !settings.sniffing_enabled && required.is_none() {
        return None;
    }
    let mut dest_override = Vec::new();
    if settings.sniff_http {
        dest_override.push("http");
    }
    if settings.sniff_tls {
        dest_override.push("tls");
    }
    if settings.sniff_quic {
        dest_override.push("quic");
    }
    if let Some(protocol) = required {
        dest_override.push(protocol);
    }

    let mut sniffing = json!({
        "enabled": true,
        "destOverride": dest_override,
        "metadataOnly": false
    });
    if settings.sniff_route_only {
        sniffing["routeOnly"] = json!(true);
    }
    Some(sniffing)
}

fn socks_inbound(tag: &str, listen: &str, port: u16, account: Option<(&str, &str)>) -> Value {
    let mut settings = json!({"auth": "noauth", "udp": true});
    if let Some((user, pass)) = account {
        settings["auth"] = json!("password");
        settings["accounts"] = json!([{"user": user, "pass": pass}]);
    }
    json!({
        "tag": tag,
        "listen": listen,
        "port": port,
        "protocol": "socks",
        "settings": settings
    })
}

fn http_inbound(tag: &str, listen: &str, port: u16, account: Option<(&str, &str)>) -> Value {
    let mut settings = json!({});
    if let Some((user, pass)) = account {
        settings["accounts"] = json!([{"user": user, "pass": pass}]);
    }
    json!({
        "tag": tag,
        "listen": listen,
        "port": port,
        "protocol": "http",
        "settings": settings
    })
}

fn api_inbound(port: u16) -> Value {
    json!({
        "tag": "api",
        "listen": "127.0.0.1",
        "port": port,
        "protocol": "dokodemo-door",
        "settings": {"address": "127.0.0.1"}
    })
}

/// Routes the API inbound to Xray's handler and sends everything else that was
/// not matched by the bypass rules through the node balancer, whose selection
/// can be overridden at runtime.
fn add_hot_switch_routing(routing: &mut Value) {
    if !routing.is_object() {
        *routing = json!({});
    }
    let object = routing.as_object_mut().expect("routing is an object");
    let rules = object
        .entry("rules".to_string())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .expect("routing rules are an array");
    rules.insert(
        0,
        json!({"type": "field", "inboundTag": ["api"], "outboundTag": "api"}),
    );
    // A field is required on every rule; `network` makes this one match all
    // proxied traffic without restricting protocols.
    rules.push(json!({
        "type": "field",
        "network": "tcp,udp",
        "balancerTag": HOT_SWITCH_BALANCER
    }));
    let balancer = json!({
        "tag": HOT_SWITCH_BALANCER,
        "selector": [HOT_NODE_TAG_PREFIX]
    });
    object.insert("balancers".to_string(), json!([balancer]));
}

fn base_config(
    outbounds: Vec<Value>,
    socks_port: u16,
    http_port: u16,
    lan_ports: Option<(u16, u16)>,
    mut routing: Value,
    settings: &XraySettings,
    api_port: Option<u16>,
) -> Value {
    let mut inbounds = local_inbounds(socks_port, http_port, lan_ports, settings);
    if settings.tun_enabled {
        if let Some(inbounds) = inbounds.as_array_mut() {
            inbounds.push(tun_inbound(settings));
        }
    }
    // The API inbound lets the app override the balancer without a restart.
    if let Some(api_port) = api_port {
        if let Some(inbounds) = inbounds.as_array_mut() {
            inbounds.push(api_inbound(api_port));
        }
    }

    let mut outbounds = outbounds;
    outbounds.push(json!({"tag": "direct", "protocol": "freedom"}));
    outbounds.push(json!({"tag": "block", "protocol": "blackhole"}));
    if settings.tun_enabled {
        // DNS queries captured by the TUN inbound are routed to this outbound
        // so the built-in DNS server (and FakeDNS) can answer them.
        outbounds.push(json!({"tag": "dns-out", "protocol": "dns"}));
    }
    if api_port.is_some() {
        outbounds.push(json!({"tag": "api", "protocol": "freedom"}));
        add_hot_switch_routing(&mut routing);
    }
    apply_fragment(&mut outbounds, settings);
    for outbound in outbounds.iter_mut() {
        apply_sockopt(outbound, settings);
    }

    let proxy_domains = outbound_server_domains(&outbounds);
    let mut config = json!({
        "log": {"loglevel": settings.log_level},
        "inbounds": inbounds,
        "outbounds": outbounds,
        "routing": routing
    });
    if api_port.is_some() {
        config["api"] = json!({
            "tag": "api",
            "services": ["HandlerService", "RoutingService", "StatsService"]
        });
        // StatsService only reports counters that the policy enables.
        config["stats"] = json!({});
        config["policy"] = json!({"system": stats_policy()});
    }

    if let Some(dns) = managed_dns(settings, &proxy_domains) {
        config["dns"] = dns;
    }
    if let Some(fake_dns) = fake_dns_config(settings) {
        config["fakedns"] = fake_dns;
    }
    config
}

/// FakeDNS only has an effect when TUN owns the client's DNS traffic and its
/// sniffing can turn a fake IP back into a domain.
fn fake_dns_active(settings: &XraySettings) -> bool {
    settings.tun_enabled && settings.fake_dns_enabled
}

/// The TUN interface and DNS address the app should install as the system
/// resolver for FakeDNS.
///
/// FakeDNS only sees a query when the packet enters the TUN, and the system
/// resolver usually sits on loopback (systemd-resolved's stub) or the LAN
/// router, so its queries follow a more specific route and never reach the
/// tunnel. The takeover target must route through the tunnel: the gateway
/// itself is a local address, so its neighbour is used instead. A `/32`
/// gateway has no neighbour. The takeover also needs a DNS configuration that
/// does not fall back to the system resolver, or the nameserver would query
/// itself.
pub(crate) fn fake_dns_takeover(settings: &XraySettings) -> Option<(String, String)> {
    if !cfg!(target_os = "linux") || !fake_dns_active(settings) {
        return None;
    }
    fake_dns_dns_server(settings)?;
    let interface = settings.tun_name.trim();
    if interface.is_empty() {
        return None;
    }

    let (address, prefix) = settings.tun_gateway.trim().split_once('/')?;
    let address: Ipv4Addr = address.parse().ok()?;
    let prefix: u32 = prefix.parse().ok()?;
    if prefix >= 32 {
        return None;
    }
    let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
    let next = u32::from(address).checked_add(1)?;
    if next & mask != u32::from(address) & mask {
        return None;
    }
    Some((interface.to_string(), Ipv4Addr::from(next).to_string()))
}

/// A resolver for the DNS slots that must not use the system resolver.
///
/// Once the takeover points the system resolver at the tunnel, a `localhost`
/// server means "ask the taken-over resolver", which loops back into Xray's
/// own DNS. Use the user's local resolver when it is an IP-based address
/// outside the TUN, otherwise the resolver the system would have used.
fn fake_dns_dns_server(settings: &XraySettings) -> Option<String> {
    let local = settings.local_dns.trim();
    if !local.is_empty()
        && dns_server_needs_no_system_lookup(local)
        && !dns_server_inside_tun(settings, local)
    {
        return Some(local.to_string());
    }
    system_resolver_address(settings)
}

/// The host part of an Xray DNS server string (`1.1.1.1:53`,
/// `https://1.1.1.1/dns-query`, `[2001:db8::1]:53`, ...).
fn dns_server_host(value: &str) -> &str {
    let address = value.split_once("://").map_or(value, |(_, rest)| rest);
    let authority = address.split(['/', '?']).next().unwrap_or("");
    if let Some(rest) = authority.strip_prefix('[') {
        rest.split_once(']').map_or("", |(host, _)| host)
    } else if let Some((host, _)) = authority.rsplit_once(':') {
        host
    } else {
        authority
    }
}

/// Whether Xray can dial this DNS server without resolving a hostname through
/// the system resolver first.
fn dns_server_needs_no_system_lookup(value: &str) -> bool {
    dns_server_host(value).parse::<IpAddr>().is_ok()
}

/// A resolver inside the TUN prefix would route back into the tunnel and
/// loop; the takeover target lives there.
fn dns_server_inside_tun(settings: &XraySettings, value: &str) -> bool {
    match dns_server_host(value).parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => inside_tun(address, tun_ipv4_network(settings)),
        Ok(IpAddr::V6(address)) => settings.ipv6_enabled && ipv6_inside_tun(address),
        Err(_) => false,
    }
}

/// Whether an IPv6 resolver sits inside the TUN gateway prefix. Xray adds
/// `TUN_IPV6_GATEWAY` whenever IPv6 is enabled, so such a resolver would be
/// routed back into the tunnel and loop.
fn ipv6_inside_tun(address: Ipv6Addr) -> bool {
    let Some((gateway, prefix)) = TUN_IPV6_GATEWAY.split_once('/') else {
        return false;
    };
    let (Ok(gateway), Ok(prefix)) = (gateway.parse::<Ipv6Addr>(), prefix.parse::<u32>()) else {
        return false;
    };
    if prefix > 128 {
        return false;
    }
    let mask = u128::MAX.checked_shl(128 - prefix).unwrap_or(0);
    u128::from(address) & mask == u128::from(gateway) & mask
}

/// The resolver the active system configuration forwards to.
///
/// systemd-resolved is reached over loopback, so its uplink servers come from
/// `/run/systemd/resolve/resolv.conf`. Other setups list the real servers in
/// `/etc/resolv.conf`. Loopback, link-local and TUN-side entries are skipped
/// because Xray cannot use them without going back through the tunnel (a
/// previous takeover can leave the TUN address first in the uplink file).
fn system_resolver_address(settings: &XraySettings) -> Option<String> {
    let active = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let uplink =
        if nameserver_addresses(&active).contains(&IpAddr::V4(Ipv4Addr::new(127, 0, 0, 53))) {
            std::fs::read_to_string("/run/systemd/resolve/resolv.conf").ok()
        } else {
            None
        };
    let contents = match uplink.as_deref() {
        Some(uplink) if !nameserver_addresses(uplink).is_empty() => uplink,
        _ => active.as_str(),
    };
    let addresses = nameserver_addresses(contents);
    let tun_network = tun_ipv4_network(settings);
    addresses
        .iter()
        .find(|address| {
            matches!(address, IpAddr::V4(address)
                if usable_resolver_v4(*address) && !inside_tun(*address, tun_network))
        })
        .or_else(|| {
            addresses.iter().find(
                |address| matches!(address, IpAddr::V6(address) if usable_resolver_v6(*address)),
            )
        })
        .map(ToString::to_string)
}

/// The TUN's IPv4 network as `(network, mask)`.
fn tun_ipv4_network(settings: &XraySettings) -> Option<(u32, u32)> {
    let (address, prefix) = settings.tun_gateway.trim().split_once('/')?;
    let address: Ipv4Addr = address.parse().ok()?;
    let prefix: u32 = prefix.parse().ok()?;
    if prefix > 32 {
        return None;
    }
    let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
    Some((u32::from(address) & mask, mask))
}

fn inside_tun(address: Ipv4Addr, network: Option<(u32, u32)>) -> bool {
    network.is_some_and(|(network, mask)| u32::from(address) & mask == network)
}

fn nameserver_addresses(contents: &str) -> Vec<IpAddr> {
    contents
        .lines()
        .filter_map(|line| -> Option<IpAddr> {
            let mut fields = line.split_whitespace();
            if fields.next() != Some("nameserver") {
                return None;
            }
            // systemd-resolved can list scoped addresses such as `fe80::1%3`;
            // those do not parse as an IpAddr and are skipped.
            fields.next()?.parse().ok()
        })
        .collect()
}

fn usable_resolver_v4(address: Ipv4Addr) -> bool {
    !address.is_loopback()
        && !address.is_link_local()
        && !address.is_unspecified()
        && !address.is_multicast()
}

fn usable_resolver_v6(address: Ipv6Addr) -> bool {
    !address.is_loopback()
        && !address.is_unicast_link_local()
        && !address.is_unspecified()
        && !address.is_multicast()
}

fn tun_inbound(settings: &XraySettings) -> Value {
    let mut tun = Map::new();
    let name = settings.tun_name.trim();
    if !name.is_empty() {
        tun.insert("name".to_string(), json!(name));
    }
    tun.insert("mtu".to_string(), json!(settings.tun_mtu));

    let mut gateways = vec![json!(settings.tun_gateway.trim())];
    if settings.ipv6_enabled {
        gateways.push(json!(TUN_IPV6_GATEWAY));
    }
    tun.insert("gateway".to_string(), Value::Array(gateways));

    // This field only takes effect on Windows, where Xray owns the interface
    // DNS. On Linux the app configures systemd-resolved itself (see
    // `fake_dns_takeover`).
    if settings
        .local_dns
        .trim()
        .parse::<std::net::IpAddr>()
        .is_ok()
    {
        tun.insert("dns".to_string(), json!([settings.local_dns.trim()]));
    }

    if settings.tun_auto_route {
        // Strict routing uses two half-default routes: being more specific than
        // any existing 0.0.0.0/0 or ::/0, they win regardless of its metric.
        let mut routes = if settings.tun_strict_route {
            vec![json!("0.0.0.0/1"), json!("128.0.0.0/1")]
        } else {
            vec![json!("0.0.0.0/0")]
        };
        if settings.ipv6_enabled {
            if settings.tun_strict_route {
                routes.push(json!("::/1"));
                routes.push(json!("8000::/1"));
            } else {
                routes.push(json!("::/0"));
            }
        }
        tun.insert("autoSystemRoutingTable".to_string(), Value::Array(routes));
        // Without this Xray's own outbound traffic can be routed back into the
        // TUN device and loop forever.
        tun.insert("autoOutboundsInterface".to_string(), json!("auto"));
    }

    let mut inbound = json!({
        "tag": "cloak-tun-in",
        "protocol": "tun",
        "settings": Value::Object(tun)
    });
    // FakeDNS cannot work without sniffing, so it stays on even when the user
    // disabled sniffing for the proxy inbounds.
    if let Some(sniffing) =
        sniffing_config(settings, fake_dns_active(settings).then_some("fakedns"))
    {
        inbound["sniffing"] = sniffing;
    }
    inbound
}

/// Chains every proxy outbound through a freedom outbound that splits its TLS
/// ClientHello into fragments, which some networks use to detect (and block)
/// proxy connections.
///
/// The fragment outbound is appended last so it never becomes the default
/// outbound; it is only reachable through `sockopt.dialerProxy`.
fn apply_fragment(outbounds: &mut Vec<Value>, settings: &XraySettings) {
    if !settings.fragment_enabled {
        return;
    }

    let mut applied = false;
    for outbound in outbounds.iter_mut() {
        let Some(object) = outbound.as_object_mut() else {
            continue;
        };
        let protocol = object
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !PROXY_PROTOCOLS.contains(&protocol) {
            continue;
        }
        let stream = object.entry("streamSettings").or_insert_with(|| json!({}));
        let Some(stream) = stream.as_object_mut() else {
            continue;
        };
        let sockopt = stream.entry("sockopt").or_insert_with(|| json!({}));
        let Some(sockopt) = sockopt.as_object_mut() else {
            continue;
        };
        // A subscription-provided dialer proxy wins over the built-in one.
        if sockopt.contains_key("dialerProxy") {
            continue;
        }
        sockopt.insert("dialerProxy".to_string(), json!(FRAGMENT_TAG));
        applied = true;
    }

    if applied {
        outbounds.push(json!({
            "tag": FRAGMENT_TAG,
            "protocol": "freedom",
            "settings": {
                "fragment": {
                    "packets": settings.fragment_packets.trim(),
                    "length": settings.fragment_length.trim(),
                    "interval": settings.fragment_interval.trim()
                }
            }
        }));
    }
}

/// Hostnames the proxy outbounds dial.
///
/// FakeDNS must resolve its own server through the real resolver: once the
/// taken-over system resolver sends every query into the tunnel, a fake answer
/// for the node's hostname makes the core dial an address that only exists
/// inside the tunnel.
fn outbound_server_domains(outbounds: &[Value]) -> Vec<String> {
    let mut domains = Vec::new();
    for outbound in outbounds {
        let Some(object) = outbound.as_object() else {
            continue;
        };
        let protocol = object
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !PROXY_PROTOCOLS.contains(&protocol) {
            continue;
        }
        let Some(settings) = object.get("settings").and_then(Value::as_object) else {
            continue;
        };
        // Simplified outbounds keep the server at `settings.address`; classic
        // shapes use `vnext` or `servers`.
        if let Some(address) = settings.get("address").and_then(Value::as_str) {
            push_server_domain(&mut domains, address);
        }
        for key in ["vnext", "servers"] {
            let Some(entries) = settings.get(key).and_then(Value::as_array) else {
                continue;
            };
            for entry in entries {
                if let Some(address) = entry.get("address").and_then(Value::as_str) {
                    push_server_domain(&mut domains, address);
                }
            }
        }
    }
    domains
}

fn push_server_domain(domains: &mut Vec<String>, address: &str) {
    if address.parse::<IpAddr>().is_err() && !domains.iter().any(|domain| domain == address) {
        domains.push(address.to_string());
    }
}

fn managed_dns(settings: &XraySettings, proxy_domains: &[String]) -> Option<Value> {
    let has_geosite = geo_asset_directory().join("geosite.dat").is_file();
    dns_config(settings, has_geosite, proxy_domains)
}

fn dns_config(
    settings: &XraySettings,
    has_geosite: bool,
    proxy_domains: &[String],
) -> Option<Value> {
    let local_dns = settings.local_dns.trim();
    let remote_dns = settings.remote_dns.trim();
    let fake_dns = fake_dns_active(settings);

    // Keep the previous behaviour (system DNS, both address families) when no
    // custom DNS option is in play.
    if local_dns.is_empty()
        && remote_dns.is_empty()
        && !fake_dns
        && !settings.dns_use_system_hosts
        && settings.ipv6_enabled
    {
        return None;
    }

    let mut bypass_domains: Vec<String> = Vec::new();
    if has_geosite {
        if settings.bypass_private {
            bypass_domains.push("geosite:private".to_string());
        }
        if settings.bypass_cn {
            bypass_domains.push("geosite:cn".to_string());
        }
    }
    bypass_domains.extend(bypass_entries(&settings.bypass_list).domains);
    if fake_dns {
        // The proxy's own server hostnames have to resolve through the real
        // resolver; otherwise the taken-over system resolver answers them with
        // a fake address and the core cannot connect to its node.
        bypass_domains.extend(proxy_domains.iter().map(|domain| format!("full:{domain}")));
    }
    dedupe(&mut bypass_domains);

    let mut servers = Vec::new();

    // The takeover points the system resolver at the tunnel, so a `localhost`
    // server would resolve back into the tunnel and loop. FakeDNS uses the
    // resolver the system would have used instead.
    let fake_dns_server = if fake_dns {
        fake_dns_dns_server(settings)
    } else {
        None
    };
    let local_fallback = fake_dns_server.as_deref().unwrap_or("localhost");

    // Bypassed domains must resolve through the local resolver: the proxy's
    // DNS would answer with an address from the exit's region, which is wrong
    // for traffic that is about to connect directly.
    let scoped_local = if fake_dns {
        // FakeDNS must use the same explicit resolver as the fallback; the
        // user's Local DNS is only used when it is loop-free and routable
        // outside the tunnel (see `fake_dns_dns_server`).
        Some(local_fallback)
    } else if !local_dns.is_empty() {
        Some(local_dns)
    } else if !remote_dns.is_empty() {
        // With no local server configured, the system resolver still has to
        // answer bypassed domains instead of the remote one.
        Some("localhost")
    } else {
        None
    };
    if let Some(resolver) = scoped_local {
        if !bypass_domains.is_empty() {
            servers.push(json!({
                "address": resolver,
                "domains": bypass_domains,
                "skipFallback": true
            }));
        } else if remote_dns.is_empty() {
            // Nothing to scope it to, so the local resolver answers everything.
            servers.push(json!(resolver));
        }
    }

    if fake_dns {
        // FakeDNS answers proxied domains itself; a remote resolver would never
        // be asked for them.
        servers.push(json!("fakedns"));
    } else if !remote_dns.is_empty() {
        servers.push(json!(remote_dns));
    }

    // Without a remote resolver the local resolver is the final fallback for
    // everything that was not bypassed. With one, using the system resolver as
    // a fallback would leak those queries.
    if remote_dns.is_empty() || fake_dns {
        servers.push(json!(local_fallback));
    }

    let mut dns = json!({
        "servers": servers,
        "queryStrategy": if settings.ipv6_enabled { "UseIP" } else { "UseIPv4" }
    });
    if settings.dns_use_system_hosts {
        dns["useSystemHosts"] = json!(true);
    }
    Some(dns)
}

fn fake_dns_config(settings: &XraySettings) -> Option<Value> {
    if !fake_dns_active(settings) {
        return None;
    }
    let pool = |address: &str| {
        json!({
            "ipPool": address,
            "poolSize": settings.fake_dns_pool_size
        })
    };
    let ipv4 = pool(settings.fake_dns_ip_pool.trim());

    if settings.ipv6_enabled {
        Some(json!([ipv4, pool(DEFAULT_FAKE_DNS_IPV6_POOL)]))
    } else {
        Some(ipv4)
    }
}

/// Adds Xray's outbound multiplexing to a generated proxy outbound.
fn apply_mux(outbound: &mut Value, settings: &XraySettings) {
    let Some(object) = outbound.as_object_mut() else {
        return;
    };
    if settings.mux_enabled {
        let mut mux = json!({"enabled": true, "concurrency": settings.mux_concurrency});
        if settings.mux_xudp_concurrency > 0 {
            mux["xudpConcurrency"] = json!(settings.mux_xudp_concurrency);
            mux["xudpProxyUDP443"] = json!(settings.mux_proxy_udp443);
        }
        object.insert("mux".to_string(), mux);
    }
}

/// Adds the confirmed sockopt dialer options to a proxy outbound.
fn apply_sockopt(outbound: &mut Value, settings: &XraySettings) {
    if !settings.sockopt_tcp_fast_open && settings.sockopt_tcpcongestion.trim().is_empty() {
        return;
    }
    let Some(object) = outbound.as_object_mut() else {
        return;
    };
    let protocol = object
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !PROXY_PROTOCOLS.contains(&protocol) {
        return;
    }
    let stream = object
        .entry("streamSettings".to_string())
        .or_insert_with(|| json!({}));
    let Some(stream) = stream.as_object_mut() else {
        return;
    };
    let sockopt = stream
        .entry("sockopt".to_string())
        .or_insert_with(|| json!({}));
    let Some(sockopt) = sockopt.as_object_mut() else {
        return;
    };

    if settings.sockopt_tcp_fast_open {
        sockopt
            .entry("tcpFastOpen".to_string())
            .or_insert_with(|| json!(true));
    }
    if !settings.sockopt_tcpcongestion.trim().is_empty() {
        sockopt
            .entry("tcpcongestion".to_string())
            .or_insert_with(|| json!(settings.sockopt_tcpcongestion.trim()));
    }
}

/// Removes repeated entries while keeping their order. Xray accepts
/// duplicates, but they make the generated config harder to read.
fn dedupe(values: &mut Vec<String>) {
    let mut seen = Vec::new();
    values.retain(|value| {
        if seen.contains(value) {
            false
        } else {
            seen.push(value.clone());
            true
        }
    });
}

/// Routing for a core started from this app: private and mainland-China
/// destinations go direct, everything else uses the selected node.
///
/// The rules are built from the GeoIP/GeoSite files managed in Settings. A
/// rule is only emitted for a database that exists because Xray refuses to
/// start when it references a missing `geoip.dat`/`geosite.dat`.
fn managed_geo_routing(settings: &XraySettings, hot_switch: bool) -> Value {
    let directory = geo_asset_directory();
    geo_routing(
        settings,
        directory.join("geosite.dat").is_file(),
        directory.join("geoip.dat").is_file(),
        hot_switch,
    )
}

fn geo_routing(
    settings: &XraySettings,
    has_geosite: bool,
    has_geoip: bool,
    hot_switch: bool,
) -> Value {
    let mut rules = Vec::new();

    // DNS traffic captured by the TUN device is answered by the built-in DNS
    // server. Without this rule queries would be proxied like normal traffic.
    if settings.tun_enabled {
        rules.push(json!({
            "type": "field",
            "inboundTag": ["cloak-tun-in"],
            "port": 53,
            "outboundTag": "dns-out"
        }));
    }

    // User rules come before the automatic bypass rules so an entry here can
    // override "Bypass mainland China" or the custom bypass list.
    for rule in outbound_rules(&settings.outbound_rules) {
        let mut value = Map::new();
        value.insert("type".to_string(), json!("field"));
        match rule.matcher {
            RuleMatcher::Domain(domain) => {
                value.insert("domain".to_string(), json!([domain]));
            }
            RuleMatcher::Ip(ip) => {
                value.insert("ip".to_string(), json!([ip]));
            }
            RuleMatcher::Process(process) => {
                value.insert("process".to_string(), json!([process]));
            }
            RuleMatcher::Port(port) => {
                value.insert("port".to_string(), json!(port));
            }
            RuleMatcher::SourcePort(port) => {
                value.insert("sourcePort".to_string(), json!(port));
            }
            RuleMatcher::LocalPort(port) => {
                value.insert("localPort".to_string(), json!(port));
            }
            RuleMatcher::Network(network) => {
                value.insert("network".to_string(), json!(network));
            }
            RuleMatcher::SourceIp(ip) => {
                value.insert("sourceIP".to_string(), json!([ip]));
            }
            RuleMatcher::LocalIp(ip) => {
                value.insert("localIP".to_string(), json!([ip]));
            }
            RuleMatcher::InboundTag(tag) => {
                value.insert("inboundTag".to_string(), json!([tag]));
            }
            RuleMatcher::Protocol(protocol) => {
                value.insert("protocol".to_string(), json!(split_list(&protocol)));
            }
            RuleMatcher::User(user) => {
                value.insert("user".to_string(), json!([user]));
            }
            RuleMatcher::VlessRoute(route) => {
                value.insert("vlessRoute".to_string(), json!(route));
            }
        }
        if rule.target == OutboundTarget::Proxy && hot_switch {
            // The single proxy outbound is replaced by one outbound per node,
            // so the balancer is the tag that still means "the proxy".
            value.insert("balancerTag".to_string(), json!(HOT_SWITCH_BALANCER));
        } else {
            value.insert("outboundTag".to_string(), json!(rule.target.tag()));
        }
        rules.push(Value::Object(value));
    }

    // Ads are matched before the direct rules so a blocked domain is not sent
    // direct just because it is also part of a bypassed region list.
    if settings.block_ads && has_geosite {
        rules.push(json!({
            "type": "field",
            "outboundTag": "block",
            "domain": ["geosite:category-ads-all"]
        }));
    }

    // QUIC is blocked before the direct rules too: the point is to make every
    // app use TCP, including apps talking to a bypassed destination.
    if settings.block_quic {
        rules.push(json!({
            "type": "field",
            "network": "udp",
            "port": 443,
            "outboundTag": "block"
        }));
    }

    let custom = bypass_entries(&settings.bypass_list);

    let mut direct_domains: Vec<String> = Vec::new();
    if has_geosite {
        if settings.bypass_private {
            direct_domains.push("geosite:private".to_string());
        }
        if settings.bypass_cn {
            direct_domains.push("geosite:cn".to_string());
        }
    }
    direct_domains.extend(custom.domains);
    // A custom entry may repeat a geo list (for example `geoip:private` while
    // "Bypass private networks" is on), which would otherwise appear twice.
    dedupe(&mut direct_domains);
    if !direct_domains.is_empty() {
        rules.push(json!({
            "type": "field",
            "outboundTag": "direct",
            "domain": direct_domains
        }));
    }

    let mut direct_ips: Vec<String> = Vec::new();
    if has_geoip {
        if settings.bypass_private {
            direct_ips.push("geoip:private".to_string());
        }
        if settings.bypass_cn {
            direct_ips.push("geoip:cn".to_string());
        }
    }
    direct_ips.extend(custom.ips);
    dedupe(&mut direct_ips);
    if !direct_ips.is_empty() {
        rules.push(json!({
            "type": "field",
            "outboundTag": "direct",
            "ip": direct_ips
        }));
    }

    // With FakeDNS the destinations are synthetic addresses, so resolving
    // domains again for IP rules would route based on the fake pool.
    let domain_strategy = if fake_dns_active(settings) {
        "AsIs"
    } else {
        settings.domain_strategy.as_str()
    };

    json!({
        "domainStrategy": domain_strategy,
        "rules": rules
    })
}

/// Returns true when Xray's config loader would reject this node outbound.
///
/// Xray 26 prohibits VLESS and Trojan without TLS/reality unless the server
/// address is a hostname or a private/special IP, and it cannot build a
/// reality outbound without a public key. One such node in a subscription
/// would otherwise make the entire hot-switch config fail to load.
fn outbound_is_unbuildable(outbound: &Value) -> bool {
    let protocol = outbound
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let security = outbound
        .pointer("/streamSettings/security")
        .and_then(Value::as_str)
        .unwrap_or("none");

    // Xray 26 removed the bare QUIC and HTTP/2 transports (replaced by XHTTP
    // stream-one over H2/H3) and refuses to load a config that uses them.
    if matches!(
        outbound
            .pointer("/streamSettings/network")
            .and_then(Value::as_str),
        Some("quic" | "http")
    ) {
        return true;
    }

    if security == "reality" {
        let public_key = outbound
            .pointer("/streamSettings/realitySettings/publicKey")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return public_key.trim().is_empty();
    }
    if security == "tls" || !matches!(protocol, "vless" | "trojan") {
        return false;
    }

    let address = outbound
        .pointer("/settings/address")
        .or_else(|| outbound.pointer("/settings/vnext/0/address"))
        .or_else(|| outbound.pointer("/settings/servers/0/address"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    address
        .parse::<IpAddr>()
        .is_ok_and(|address| !is_private_address(address))
}

/// Mirrors the address ranges Xray treats as private when it checks whether a
/// plain-text node is allowed: hostnames are always fine, and these IP ranges
/// (including documentation, link-local, multicast and CGNAT) are exempt.
fn is_private_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let octets = address.octets();
            address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_broadcast()
                || address.is_documentation()
                || address.is_unspecified()
                || address.is_multicast()
                || octets[0] == 0
                || (octets[0] == 100 && (64..=127).contains(&octets[1]))
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
                || (octets[0] == 198 && matches!(octets[1], 18 | 19))
                || octets[0] >= 240
        }
        IpAddr::V6(address) => {
            address.is_loopback()
                || address.is_unspecified()
                || address.is_unique_local()
                || address.is_unicast_link_local()
                || address.is_multicast()
        }
    }
}

/// Builds one outbound per distinct node so the balancer can switch between
/// them without restarting the core.
///
/// Nodes whose protocol Xray cannot run are skipped; the selected node was
/// already validated by [`select_proxy_uri`], so it is always present here.
fn node_outbounds(payload: &str, settings: &XraySettings) -> (Vec<Value>, Vec<HotNode>) {
    let mut outbounds = Vec::new();
    let mut nodes = Vec::new();
    let mut seen = Vec::new();

    for line in payload
        .lines()
        .map(|line| line.trim().trim_start_matches('\u{feff}'))
    {
        let Some(node) = parse_proxy_uri(line) else {
            continue;
        };
        let key = subscription_node_key(&node);
        if seen.contains(&key) {
            continue;
        }
        let Ok((mut outbound, _)) = outbound_from_uri(line) else {
            continue;
        };
        // Xray refuses to start with an outbound it cannot build, which would
        // take every other node down with it.
        if outbound_is_unbuildable(&outbound) {
            continue;
        }
        apply_mux(&mut outbound, settings);
        let tag = format!("{HOT_NODE_TAG_PREFIX}{}", outbounds.len());
        outbound["tag"] = serde_json::json!(tag);
        seen.push(key.clone());
        nodes.push(HotNode {
            key,
            name: Some(node.name),
            tag: tag.clone(),
        });
        outbounds.push(outbound);
    }

    (outbounds, nodes)
}

fn select_proxy_uri(payload: &str, selected_node_key: Option<&str>) -> Result<String, String> {
    let lines = payload
        .lines()
        .map(|line| line.trim().trim_start_matches('\u{feff}'))
        .filter(|line| !line.is_empty());

    if let Some(key) = selected_node_key {
        let mut has_any_uri = false;
        for line in lines {
            let Some(node) = parse_proxy_uri(line) else {
                continue;
            };
            has_any_uri = true;
            if subscription_node_key(&node) != key {
                continue;
            }
            // A provider can contain the selected node but with transport
            // options Xray cannot build; prepare_test_uri rejects that below.
            // The main config path falls back to the first runnable node.
            let uri = line.to_string();
            return match outbound_from_uri(&uri) {
                Ok(_) => Ok(uri),
                Err(_) => Err("The selected node cannot be run by Xray-core.".to_string()),
            };
        }
        return Err(if has_any_uri {
            "The selected node cannot be run by Xray-core.".to_string()
        } else {
            "The subscription contains no proxy links Xray can run. Xray JSON configs and \
             proxy URI lists are supported; Clash YAML subscriptions are not supported yet."
                .to_string()
        });
    }

    let mut saw_buildable = false;
    for line in lines {
        if parse_proxy_uri(line).is_none() {
            continue;
        }
        let Ok((outbound, _)) = outbound_from_uri(line) else {
            continue;
        };
        saw_buildable = true;
        if !outbound_is_unbuildable(&outbound) {
            return Ok(line.to_string());
        }
    }
    // Providers that follow the Xray link list with sing-box-only nodes
    // (Hysteria2/TUIC/AnyTLS) put those first, so the first link is not
    // necessarily one Xray can build. Pick the first runnable one instead
    // of failing the whole subscription on its position in the list.
    if saw_buildable {
        Err("The subscription has no nodes that Xray-core can run.".to_string())
    } else {
        Err(
            "The subscription contains no proxy links Xray can run. Xray JSON configs and \
             proxy URI lists are supported; Clash YAML subscriptions are not supported yet."
                .to_string(),
        )
    }
}

fn outbound_from_uri(uri: &str) -> Result<(Value, Option<String>), String> {
    let (scheme, _) = uri
        .split_once("://")
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    match scheme.to_ascii_lowercase().as_str() {
        "vless" => vless_outbound(uri),
        "vmess" => vmess_outbound(uri),
        "trojan" => trojan_outbound(uri),
        "ss" => shadowsocks_outbound(uri),
        "socks" | "socks5" => socks_outbound(uri),
        "http" | "https" => http_outbound(uri),
        other => Err(format!("{other} nodes are not supported by Xray-core.")),
    }
}

struct LinkParts {
    userinfo: String,
    host: String,
    port: u16,
    query: Vec<(String, String)>,
    name: Option<String>,
}

fn parse_link(uri: &str) -> Result<LinkParts, String> {
    let (_, rest) = uri
        .split_once("://")
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    let (rest, name) = match rest.split_once('#') {
        Some((rest, fragment)) => {
            let name = percent_decode(fragment);
            (rest, Some(name).filter(|name| !name.is_empty()))
        }
        None => (rest, None),
    };
    let (authority, query_text) = rest.split_once('?').unwrap_or((rest, ""));
    let (userinfo, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, host_port)) => (percent_decode(userinfo), host_port),
        None => (String::new(), authority),
    };
    let (host, port) = split_host_port(host_port)?;
    Ok(LinkParts {
        userinfo,
        host,
        port,
        query: parse_query(query_text),
        name,
    })
}

fn split_host_port(authority: &str) -> Result<(String, u16), String> {
    let authority = authority.split('/').next().unwrap_or(authority);
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| format!("Invalid IPv6 address in proxy link: {authority}"))?;
        let port = after
            .strip_prefix(':')
            .ok_or_else(|| format!("Missing port in proxy link: {authority}"))?
            .parse()
            .map_err(|_| format!("Invalid port in proxy link: {authority}"))?;
        Ok((host.to_string(), port))
    } else {
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or_else(|| format!("Missing port in proxy link: {authority}"))?;
        let port = port
            .parse()
            .map_err(|_| format!("Invalid port in proxy link: {authority}"))?;
        Ok((host.to_string(), port))
    }
}

fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

fn query_value<'a>(query: &'a [(String, String)], key: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(entry_key, _)| entry_key == key)
        .map(|(_, value)| value.as_str())
        .filter(|value| !value.is_empty())
}

fn percent_decode(value: &str) -> String {
    percent_encoding::percent_decode_str(value)
        .decode_utf8_lossy()
        .into_owned()
}

/// `packetEncoding` is shared by the VLESS/VMess/Trojan outbounds. `xudp` keeps
/// a UDP flow on one proxy connection; `packet` gives every packet its own.
fn packet_encoding(query: &[(String, String)]) -> Option<&str> {
    query_value(query, "packetEncoding").filter(|value| matches!(*value, "packet" | "xudp"))
}

fn decode_base64(value: &str) -> Option<String> {
    use base64::Engine;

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

#[derive(Default)]
struct StreamOptions {
    network: String,
    security: String,
    host: Option<String>,
    path: Option<String>,
    sni: Option<String>,
    fingerprint: Option<String>,
    alpn: Option<String>,
    header_type: Option<String>,
    service_name: Option<String>,
    public_key: Option<String>,
    short_id: Option<String>,
    spider_x: Option<String>,
    ech: Option<String>,
    /// XHTTP mode (`auto`, `packet-up`, `stream-up`, `stream-one`).
    mode: Option<String>,
    /// KCP obfuscation seed.
    seed: Option<String>,
    /// QUIC encryption (`none`, `aes-128-gcm`, `chacha20-poly1305`).
    quic_security: Option<String>,
    /// QUIC key for the selected encryption.
    quic_key: Option<String>,
}

fn stream_options_from_query(query: &[(String, String)]) -> StreamOptions {
    let security = query_value(query, "security").unwrap_or("none").to_string();
    StreamOptions {
        network: normalize_network(
            query_value(query, "type")
                .or_else(|| query_value(query, "network"))
                .unwrap_or("tcp"),
        ),
        security: normalize_security(&security),
        host: query_value(query, "host").map(str::to_owned),
        path: query_value(query, "path").map(str::to_owned),
        sni: query_value(query, "sni")
            .or_else(|| query_value(query, "peer"))
            .map(str::to_owned),
        fingerprint: query_value(query, "fp").map(str::to_owned),
        alpn: query_value(query, "alpn").map(str::to_owned),
        header_type: query_value(query, "headerType").map(str::to_owned),
        service_name: query_value(query, "serviceName").map(str::to_owned),
        public_key: query_value(query, "pbk").map(str::to_owned),
        short_id: query_value(query, "sid").map(str::to_owned),
        spider_x: query_value(query, "spx").map(str::to_owned),
        ech: query_value(query, "ech").map(str::to_owned),
        mode: query_value(query, "mode").map(str::to_owned),
        seed: query_value(query, "seed").map(str::to_owned),
        quic_security: query_value(query, "quicSecurity").map(str::to_owned),
        quic_key: query_value(query, "key").map(str::to_owned),
    }
}

fn normalize_network(network: &str) -> String {
    match network {
        "" => "tcp".to_string(),
        "h2" => "http".to_string(),
        other => other.to_string(),
    }
}

fn normalize_security(security: &str) -> String {
    match security {
        "tls" | "reality" => security.to_string(),
        _ => "none".to_string(),
    }
}

fn build_stream_settings(options: &StreamOptions) -> Value {
    let mut settings = Map::new();
    settings.insert("network".to_string(), json!(options.network));
    settings.insert("security".to_string(), json!(options.security));

    match options.network.as_str() {
        "ws" => {
            let mut ws = Map::new();
            if let Some(path) = &options.path {
                ws.insert("path".to_string(), json!(path));
            }
            if let Some(host) = &options.host {
                ws.insert("headers".to_string(), json!({"Host": host}));
            }
            settings.insert("wsSettings".to_string(), Value::Object(ws));
        }
        "httpupgrade" => {
            let mut upgrade = Map::new();
            if let Some(path) = &options.path {
                upgrade.insert("path".to_string(), json!(path));
            }
            if let Some(host) = &options.host {
                upgrade.insert("host".to_string(), json!(host));
            }
            settings.insert("httpupgradeSettings".to_string(), Value::Object(upgrade));
        }
        "xhttp" => {
            let mut xhttp = Map::new();
            if let Some(path) = &options.path {
                xhttp.insert("path".to_string(), json!(path));
            }
            if let Some(host) = &options.host {
                xhttp.insert("host".to_string(), json!(host));
            }
            if let Some(mode) = &options.mode {
                xhttp.insert("mode".to_string(), json!(mode));
            }
            settings.insert("xhttpSettings".to_string(), Value::Object(xhttp));
        }
        "splithttp" => {
            let mut split = Map::new();
            if let Some(path) = &options.path {
                split.insert("path".to_string(), json!(path));
            }
            if let Some(host) = &options.host {
                split.insert("host".to_string(), json!(host));
            }
            if let Some(mode) = &options.mode {
                split.insert("mode".to_string(), json!(mode));
            }
            settings.insert("splithttpSettings".to_string(), Value::Object(split));
        }
        "kcp" => {
            let mut kcp = Map::new();
            kcp.insert(
                "header".to_string(),
                json!({"type": options.header_type.clone().unwrap_or_else(|| "none".to_string())}),
            );
            if let Some(seed) = &options.seed {
                kcp.insert("seed".to_string(), json!(seed));
            }
            settings.insert("kcpSettings".to_string(), Value::Object(kcp));
        }
        "quic" => {
            let mut quic = Map::new();
            quic.insert(
                "security".to_string(),
                json!(options
                    .quic_security
                    .clone()
                    .unwrap_or_else(|| "none".to_string())),
            );
            quic.insert(
                "key".to_string(),
                json!(options.quic_key.clone().unwrap_or_default()),
            );
            quic.insert(
                "header".to_string(),
                json!({"type": options.header_type.clone().unwrap_or_else(|| "none".to_string())}),
            );
            settings.insert("quicSettings".to_string(), Value::Object(quic));
        }
        "grpc" => {
            let service = options
                .service_name
                .clone()
                .or_else(|| options.path.clone())
                .unwrap_or_default();
            settings.insert("grpcSettings".to_string(), json!({"serviceName": service}));
        }
        "http" => {
            let mut http = Map::new();
            if let Some(path) = &options.path {
                http.insert("path".to_string(), json!(path));
            }
            if let Some(host) = &options.host {
                http.insert("host".to_string(), json!([host]));
            }
            settings.insert("httpSettings".to_string(), Value::Object(http));
        }
        "tcp" if options.header_type.as_deref() == Some("http") => {
            settings.insert(
                "tcpSettings".to_string(),
                json!({
                    "header": {
                        "type": "http",
                        "request": {
                            "path": [options.path.clone().unwrap_or_else(|| "/".to_string())],
                            "headers": {
                                "Host": [options.host.clone().unwrap_or_default()]
                            }
                        }
                    }
                }),
            );
        }
        _ => {}
    }

    match options.security.as_str() {
        "tls" => {
            let mut tls = Map::new();
            if let Some(sni) = &options.sni {
                tls.insert("serverName".to_string(), json!(sni));
            }
            if let Some(fingerprint) = &options.fingerprint {
                tls.insert("fingerprint".to_string(), json!(fingerprint));
            }
            if let Some(alpn) = &options.alpn {
                tls.insert("alpn".to_string(), json!(split_csv(alpn)));
            }
            // Xray resolves "domain+https://doh/dns-query" itself and injects
            // the ECH config into the ClientHello.
            if let Some(ech) = &options.ech {
                tls.insert("echConfigList".to_string(), json!(ech));
            }
            settings.insert("tlsSettings".to_string(), Value::Object(tls));
        }
        "reality" => {
            let mut reality = Map::new();
            if let Some(sni) = &options.sni {
                reality.insert("serverName".to_string(), json!(sni));
            }
            if let Some(fingerprint) = &options.fingerprint {
                reality.insert("fingerprint".to_string(), json!(fingerprint));
            }
            if let Some(public_key) = &options.public_key {
                reality.insert("publicKey".to_string(), json!(public_key));
            }
            if let Some(short_id) = &options.short_id {
                reality.insert("shortId".to_string(), json!(short_id));
            }
            if let Some(spider_x) = &options.spider_x {
                reality.insert("spiderX".to_string(), json!(spider_x));
            }
            settings.insert("realitySettings".to_string(), Value::Object(reality));
        }
        _ => {}
    }

    Value::Object(settings)
}

fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn outbound(tag: &str, protocol: &str, settings: Value, stream: Option<Value>) -> Value {
    let mut outbound = Map::new();
    outbound.insert("tag".to_string(), json!(tag));
    outbound.insert("protocol".to_string(), json!(protocol));
    outbound.insert("settings".to_string(), settings);
    if let Some(stream) = stream {
        outbound.insert("streamSettings".to_string(), stream);
    }
    Value::Object(outbound)
}

fn vless_outbound(uri: &str) -> Result<(Value, Option<String>), String> {
    let link = parse_link(uri)?;
    if link.userinfo.is_empty() {
        return Err("VLESS link is missing its user id.".to_string());
    }

    // Xray 26.12 removed VLESS outbound `settings.vnext`; address, port and the
    // user fields now live directly in `settings`.
    let mut settings = Map::new();
    settings.insert("address".to_string(), json!(link.host));
    settings.insert("port".to_string(), json!(link.port));
    settings.insert("id".to_string(), json!(link.userinfo));
    settings.insert(
        "encryption".to_string(),
        json!(query_value(&link.query, "encryption").unwrap_or("none")),
    );
    if let Some(flow) = query_value(&link.query, "flow") {
        settings.insert("flow".to_string(), json!(flow));
    }
    if let Some(encoding) = packet_encoding(&link.query) {
        settings.insert("packetEncoding".to_string(), json!(encoding));
    }
    let stream = build_stream_settings(&stream_options_from_query(&link.query));
    Ok((
        outbound("proxy", "vless", Value::Object(settings), Some(stream)),
        link.name,
    ))
}

fn vmess_outbound(uri: &str) -> Result<(Value, Option<String>), String> {
    let encoded = uri
        .split_once("://")
        .map(|(_, rest)| rest)
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    let encoded = encoded.split(['#', '?']).next().unwrap_or(encoded);
    let decoded = decode_base64(encoded)
        .ok_or_else(|| "VMess link payload is not valid base64.".to_string())?;
    let payload: Value = serde_json::from_str(&decoded)
        .map_err(|error| format!("Invalid VMess link payload: {error}"))?;

    let address = string_field(&payload, "add")
        .ok_or_else(|| "VMess link is missing its server address.".to_string())?;
    let port = port_field(&payload, "port")?;
    let id = string_field(&payload, "id")
        .ok_or_else(|| "VMess link is missing its user id.".to_string())?;
    let alter_id = payload
        .get("aid")
        .map(|value| match value {
            Value::Number(number) => number.as_u64().unwrap_or(0),
            Value::String(text) => text.parse().unwrap_or(0),
            _ => 0,
        })
        .unwrap_or(0);
    let security = string_field(&payload, "scy").unwrap_or_else(|| "auto".to_string());
    let tls = string_field(&payload, "tls").unwrap_or_default();
    let host = string_field(&payload, "host");
    let options = StreamOptions {
        network: normalize_network(&string_field(&payload, "net").unwrap_or_else(|| "tcp".into())),
        security: normalize_security(if tls == "tls" || tls == "reality" {
            tls.as_str()
        } else {
            "none"
        }),
        host: host.clone(),
        path: string_field(&payload, "path"),
        sni: string_field(&payload, "sni").or(host),
        fingerprint: string_field(&payload, "fp"),
        alpn: string_field(&payload, "alpn"),
        header_type: string_field(&payload, "type"),
        service_name: string_field(&payload, "serviceName"),
        ..StreamOptions::default()
    };

    // Xray 26.12 removed VMess outbound `settings.vnext` as well; flatten the
    // server and user fields into `settings`.
    let mut settings = json!({
        "address": address,
        "port": port,
        "id": id,
        "alterId": alter_id,
        "security": security
    });
    if let Some(encoding) = payload
        .get("packetEncoding")
        .and_then(Value::as_str)
        .filter(|value| matches!(*value, "packet" | "xudp"))
    {
        settings["packetEncoding"] = json!(encoding);
    }
    let stream = build_stream_settings(&options);
    Ok((
        outbound("proxy", "vmess", settings, Some(stream)),
        string_field(&payload, "ps"),
    ))
}

fn trojan_outbound(uri: &str) -> Result<(Value, Option<String>), String> {
    let link = parse_link(uri)?;
    if link.userinfo.is_empty() {
        return Err("Trojan link is missing its password.".to_string());
    }

    let mut options = stream_options_from_query(&link.query);
    if query_value(&link.query, "security").is_none() {
        options.security = "tls".to_string();
    }
    if options.sni.is_none() {
        options.sni = Some(link.host.clone());
    }

    let mut settings = json!({
        "servers": [{
            "address": link.host,
            "port": link.port,
            "password": link.userinfo
        }]
    });
    if let Some(encoding) = packet_encoding(&link.query) {
        settings["servers"][0]["packetEncoding"] = json!(encoding);
    }
    let stream = build_stream_settings(&options);
    Ok((
        outbound("proxy", "trojan", settings, Some(stream)),
        link.name,
    ))
}

fn shadowsocks_outbound(uri: &str) -> Result<(Value, Option<String>), String> {
    let (_, rest) = uri
        .split_once("://")
        .ok_or_else(|| format!("Invalid proxy link: {uri}"))?;
    let (rest, name) = match rest.split_once('#') {
        Some((rest, fragment)) => {
            let name = percent_decode(fragment);
            (rest, Some(name).filter(|name| !name.is_empty()))
        }
        None => (rest, None),
    };
    let (authority, query_text) = rest.split_once('?').unwrap_or((rest, ""));
    if parse_query(query_text)
        .iter()
        .any(|(key, value)| key == "plugin" && !value.is_empty())
    {
        return Err("Shadowsocks plugin links are not supported by Xray-core yet.".to_string());
    }

    let (method, password, host, port) =
        if let Some((userinfo, host_port)) = authority.rsplit_once('@') {
            let credentials = decode_base64(userinfo)
                .filter(|decoded| decoded.contains(':'))
                .unwrap_or_else(|| percent_decode(userinfo));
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

    let settings = json!({
        "servers": [{
            "address": host,
            "port": port,
            "method": method,
            "password": password
        }]
    });
    Ok((outbound("proxy", "shadowsocks", settings, None), name))
}

fn socks_outbound(uri: &str) -> Result<(Value, Option<String>), String> {
    let link = parse_link(uri)?;
    let mut server = Map::new();
    server.insert("address".to_string(), json!(link.host));
    server.insert("port".to_string(), json!(link.port));
    if !link.userinfo.is_empty() {
        let (user, pass) = split_credentials(&link.userinfo);
        server.insert("users".to_string(), json!([{"user": user, "pass": pass}]));
    }
    let settings = json!({"servers": [Value::Object(server)]});
    Ok((outbound("proxy", "socks", settings, None), link.name))
}

fn http_outbound(uri: &str) -> Result<(Value, Option<String>), String> {
    let link = parse_link(uri)?;
    let mut server = Map::new();
    server.insert("address".to_string(), json!(link.host));
    server.insert("port".to_string(), json!(link.port));
    if !link.userinfo.is_empty() {
        let (user, pass) = split_credentials(&link.userinfo);
        server.insert("users".to_string(), json!([{"user": user, "pass": pass}]));
    }

    let is_tls = uri
        .split_once("://")
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https"));
    let stream = is_tls.then(|| {
        json!({
            "network": "tcp",
            "security": "tls",
            "tlsSettings": {"serverName": link.host}
        })
    });
    let settings = json!({"servers": [Value::Object(server)]});
    Ok((outbound("proxy", "http", settings, stream), link.name))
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

fn string_field(value: &Value, key: &str) -> Option<String> {
    match value.get(key)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn port_field(value: &Value, key: &str) -> Result<u16, String> {
    match value
        .get(key)
        .ok_or_else(|| "VMess link is missing its server port.".to_string())?
    {
        Value::Number(number) => number
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .ok_or_else(|| "VMess link has an invalid port.".to_string()),
        Value::String(text) => text
            .parse()
            .map_err(|_| "VMess link has an invalid port.".to_string()),
        _ => Err("VMess link is missing its server port.".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_runnable_node_is_chosen_when_the_list_starts_with_sing_box_only_protocols() {
        let payload = "hysteria2://secret@a.example:443#HY2\n\
                       tuic://uuid@b.example:443#TUIC\n\
                       vless://id@c.example:443?security=none#VLESS";
        // No persisted selection: the builder must skip the links it cannot
        // build instead of failing the entire subscription.
        let prepared = prepare_with_settings(
            payload,
            None,
            2080,
            2081,
            None,
            Some(10085),
            &XraySettings::default(),
        )
        .unwrap();
        assert!(prepared.hot_switch.is_some());
    }

    #[test]
    fn hot_switch_configs_put_every_node_behind_a_balancer() {
        let payload = "vless://id@a.example:443?security=none#A\n\
                       vless://id@b.example:443?security=none#B\n\
                       hysteria2://secret@c.example:443#C";
        let second = parse_proxy_uri("vless://id@b.example:443?security=none#B").unwrap();
        let second_key = subscription_node_key(&second);

        let prepared = prepare_with_settings(
            payload,
            Some(&second_key),
            2080,
            2081,
            None,
            Some(10085),
            &XraySettings::default(),
        )
        .unwrap();

        let hot = prepared.hot_switch.as_ref().unwrap();
        assert_eq!(hot.api_port, 10085);
        assert_eq!(hot.balancer, HOT_SWITCH_BALANCER);
        // The unsupported hysteria2 link is skipped instead of blocking the
        // whole subscription, and the selected node is tag 1.
        assert_eq!(hot.nodes.len(), 2);
        assert_eq!(hot.nodes[0].tag, "cloak-node-0");
        assert_eq!(hot.nodes[1].tag, "cloak-node-1");
        assert_eq!(hot.selected_tag, "cloak-node-1");

        let outbounds = prepared.config["outbounds"].as_array().unwrap();
        assert_eq!(outbounds[0]["tag"], "cloak-node-0");
        assert_eq!(outbounds[0]["protocol"], "vless");
        assert_eq!(outbounds[1]["tag"], "cloak-node-1");
        assert!(outbounds.iter().any(|outbound| outbound["tag"] == "direct"));
        assert!(outbounds.iter().any(|outbound| outbound["tag"] == "api"));

        assert_eq!(prepared.config["api"]["tag"], "api");
        let inbounds = prepared.config["inbounds"].as_array().unwrap();
        assert!(inbounds.iter().any(|inbound| {
            inbound["tag"] == "api"
                && inbound["protocol"] == "dokodemo-door"
                && inbound["port"] == 10085
                && inbound["listen"] == "127.0.0.1"
        }));

        let routing = &prepared.config["routing"];
        assert_eq!(routing["balancers"][0]["tag"], HOT_SWITCH_BALANCER);
        assert_eq!(
            routing["balancers"][0]["selector"],
            json!([HOT_NODE_TAG_PREFIX])
        );
        let rules = routing["rules"].as_array().unwrap();
        // The API rule comes first, and the balancer catches everything the
        // bypass rules above it did not match.
        assert_eq!(rules.first().unwrap()["inboundTag"], json!(["api"]));
        let last = rules.last().unwrap();
        assert_eq!(last["balancerTag"], HOT_SWITCH_BALANCER);
        assert_eq!(last["network"], "tcp,udp");
    }

    #[test]
    fn nodes_xray_cannot_build_are_skipped_instead_of_breaking_the_config() {
        let public = "vless://id@23.227.38.55:443?security=none#Public";
        let public_v6 =
            "vless://id@[2605:9880:200:401:135:7700:ef0a:e05]:54835?security=none#PublicV6";
        let plain_trojan = "trojan://secret@23.227.38.55:443?security=none#PlainTrojan";
        let no_key = "vless://id@no-key.example:443?security=reality#NoKey";
        let reality = "vless://id@reality.example:443?security=reality&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sni=reality.example#Reality";
        let private = "vless://id@10.0.0.5:443?security=none#Private";
        let payload =
            format!("{public}\n{public_v6}\n{plain_trojan}\n{no_key}\n{reality}\n{private}");
        // Selecting a node Xray refuses to build must not keep the core down.
        let selected = parse_proxy_uri(public).unwrap();
        let selected_key = subscription_node_key(&selected);

        let prepared = prepare_with_settings(
            &payload,
            Some(&selected_key),
            2080,
            2081,
            None,
            Some(10085),
            &XraySettings::default(),
        )
        .unwrap();
        let hot = prepared.hot_switch.as_ref().unwrap();

        let names = hot
            .nodes
            .iter()
            .map(|node| node.name.as_deref().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["Reality", "Private"]);
        assert_eq!(hot.selected_tag, hot.nodes[0].tag);
        assert_eq!(prepared.node_name.as_deref(), Some("Reality"));

        let outbounds = prepared.config["outbounds"].as_array().unwrap();
        assert!(!outbounds
            .iter()
            .any(|outbound| outbound["settings"]["address"] == "23.227.38.55"));
    }

    #[test]
    fn a_selected_node_the_subscription_does_not_contain_is_not_replaced() {
        let payload = "vless://id@a.example:443?security=none#A\n\
                       vless://id@b.example:443?security=none#B";
        let missing =
            parse_proxy_uri("vless://id@missing.example:443?security=none#Missing").unwrap();

        // A temporary test core must fail instead of measuring the first node
        // while the card reports the results for the requested one.
        let error = prepare_for_test(
            payload,
            Some(&subscription_node_key(&missing)),
            2080,
            2081,
            &XraySettings::default(),
        )
        .unwrap_err();

        assert!(error.contains("cannot be run by Xray-core"), "{error}");
    }

    #[test]
    fn a_subscription_with_no_runnable_nodes_is_reported() {
        let payload = "vless://id@23.227.38.55:443?security=none#Public\n\
                       trojan://secret@23.227.38.55:443?security=none#PlainTrojan";

        let error = prepare_with_settings(
            payload,
            None,
            2080,
            2081,
            None,
            Some(10085),
            &XraySettings::default(),
        )
        .unwrap_err();

        assert!(error.contains("no nodes that Xray-core can run"));
    }

    #[test]
    fn without_an_api_port_the_config_keeps_one_node_and_no_balancer() {
        let prepared = prepare(
            "vless://id@a.example:443?security=none#A\nvless://id@b.example:443?security=none#B",
            None,
            2080,
            2081,
        )
        .unwrap();

        assert!(prepared.hot_switch.is_none());
        assert_eq!(prepared.config["outbounds"][0]["tag"], "proxy");
        assert!(prepared.config.get("api").is_none());
        assert!(prepared.config["routing"].get("balancers").is_none());
        assert!(!prepared.config["routing"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rule| rule.get("balancerTag").is_some()));
    }

    #[test]
    fn converts_vless_ws_tls_link() {
        let uri = "vless://11111111-1111-1111-1111-111111111111@edge.example.com:443?encryption=none&security=tls&sni=cdn.example.com&type=ws&host=cdn.example.com&path=%2Fws#Tokyo";
        let prepared = prepare(uri, None, 2080, 2081).unwrap();
        let outbound = &prepared.config["outbounds"][0];

        assert_eq!(outbound["protocol"], "vless");
        assert_eq!(outbound["settings"]["address"], "edge.example.com");
        assert_eq!(outbound["settings"]["port"], 443);
        assert_eq!(
            outbound["settings"]["id"],
            "11111111-1111-1111-1111-111111111111"
        );
        assert_eq!(outbound["streamSettings"]["network"], "ws");
        assert_eq!(outbound["streamSettings"]["security"], "tls");
        assert_eq!(outbound["streamSettings"]["wsSettings"]["path"], "/ws");
        assert_eq!(
            outbound["streamSettings"]["tlsSettings"]["serverName"],
            "cdn.example.com"
        );
        assert_eq!(prepared.node_name.as_deref(), Some("Tokyo"));
        assert_eq!(prepared.socks_port, Some(2080));
        assert_eq!(prepared.http_port, Some(2081));
    }

    #[test]
    fn converts_vless_ws_tls_link_with_ech_and_ignores_allow_insecure() {
        let uri = "vless://11111111-1111-1111-1111-111111111111@edge.example.com:443?encryption=none&security=tls&sni=cdn.example.com&type=ws&host=cdn.example.com&path=%2Fws&allowInsecure=1&ech=cloudflare-ech.com%2Bhttps%3A%2F%2Fdns.alidns.com%2Fdns-query#Tokyo";
        let prepared = prepare(uri, None, 2080, 2081).unwrap();
        let tls = &prepared.config["outbounds"][0]["streamSettings"]["tlsSettings"];

        assert_eq!(
            tls["echConfigList"],
            "cloudflare-ech.com+https://dns.alidns.com/dns-query"
        );
        // Xray 26 removed `allowInsecure` and rejects a config that still has
        // it, so the link's self-signed-certificate shortcut cannot be carried
        // over and the certificate is verified normally.
        assert!(tls.get("allowInsecure").is_none());
    }

    #[test]
    fn converts_xhttp_links_to_xhttp_settings() {
        let uri = "vless://id@edge.example.com:443?security=tls&type=xhttp&host=cdn.example.com&path=%2Fx&mode=packet-up#A";
        let prepared = prepare(uri, None, 2080, 2081).unwrap();
        let stream = &prepared.config["outbounds"][0]["streamSettings"];

        assert_eq!(stream["network"], "xhttp");
        assert_eq!(stream["xhttpSettings"]["host"], "cdn.example.com");
        assert_eq!(stream["xhttpSettings"]["path"], "/x");
        assert_eq!(stream["xhttpSettings"]["mode"], "packet-up");
    }

    #[test]
    fn converts_kcp_and_quic_links_to_their_transport_settings() {
        // The converter still understands these links even though the
        // hot-switch builder skips the transports Xray 26 removed; test the
        // converter directly so that distinction stays covered.
        let (kcp, _) = outbound_from_uri(
            "vless://id@edge.example.com:443?security=none&type=kcp&headerType=dtls&seed=abc#K",
        )
        .unwrap();
        let kcp_stream = &kcp["streamSettings"];
        assert_eq!(kcp_stream["network"], "kcp");
        assert_eq!(kcp_stream["kcpSettings"]["header"]["type"], "dtls");
        assert_eq!(kcp_stream["kcpSettings"]["seed"], "abc");

        let (quic, _) = outbound_from_uri(
            "vless://id@edge.example.com:443?security=none&type=quic&quicSecurity=aes-128-gcm&key=secret&headerType=srtp#Q",
        )
        .unwrap();
        let quic_stream = &quic["streamSettings"];
        assert_eq!(quic_stream["network"], "quic");
        assert_eq!(quic_stream["quicSettings"]["security"], "aes-128-gcm");
        assert_eq!(quic_stream["quicSettings"]["key"], "secret");
        assert_eq!(quic_stream["quicSettings"]["header"]["type"], "srtp");
    }

    #[test]
    fn transports_removed_from_xray_26_are_skipped() {
        // Xray 26 removed the bare QUIC and HTTP/2 transports. A subscription
        // that only has those nodes must report that nothing can run instead
        // of writing a config the core refuses to load.
        for transport in ["quic", "http"] {
            let payload =
                format!("vless://id@edge.example.com:443?security=tls&type={transport}#N");
            let error = prepare_with_settings(
                &payload,
                None,
                2080,
                2081,
                None,
                Some(10085),
                &XraySettings::default(),
            )
            .unwrap_err();

            assert!(error.contains("no nodes"), "{transport}: {error}");
        }
    }

    #[test]
    fn packet_encoding_is_carried_into_vless_and_trojan_nodes() {
        let vless = prepare(
            "vless://id@edge.example.com:443?security=none&packetEncoding=xudp#V",
            None,
            2080,
            2081,
        )
        .unwrap();
        assert_eq!(
            vless.config["outbounds"][0]["settings"]["packetEncoding"],
            "xudp"
        );

        let trojan = prepare(
            "trojan://secret@edge.example.com:443?packetEncoding=xudp#T",
            None,
            2080,
            2081,
        )
        .unwrap();
        assert_eq!(
            trojan.config["outbounds"][0]["settings"]["servers"][0]["packetEncoding"],
            "xudp"
        );
    }

    #[test]
    fn selects_the_requested_node_from_a_uri_list() {
        let raw = "vless://id-a@a.example:443?security=none#A\nvless://id-b@b.example:443?security=none#B";
        let second = parse_proxy_uri("vless://id-b@b.example:443?security=none#B").unwrap();
        let key = subscription_node_key(&second);

        let prepared = prepare(raw, Some(&key), 2080, 2081).unwrap();
        let outbound = &prepared.config["outbounds"][0];

        assert_eq!(outbound["settings"]["address"], "b.example");
        assert_eq!(prepared.node_name.as_deref(), Some("B"));
    }

    #[test]
    fn converts_vmess_base64_json_link() {
        use base64::Engine;

        let payload = json!({
            "v": "2",
            "ps": "Hong Kong",
            "add": "hk.example.com",
            "port": "8443",
            "id": "22222222-2222-2222-2222-222222222222",
            "aid": "0",
            "scy": "auto",
            "net": "ws",
            "type": "none",
            "host": "hk.example.com",
            "path": "/ray",
            "tls": "tls",
            "sni": "hk.example.com"
        })
        .to_string();
        let uri = format!(
            "vmess://{}",
            base64::engine::general_purpose::STANDARD.encode(payload)
        );

        let prepared = prepare(&uri, None, 2080, 2081).unwrap();
        let outbound = &prepared.config["outbounds"][0];

        assert_eq!(outbound["protocol"], "vmess");
        assert_eq!(outbound["settings"]["address"], "hk.example.com");
        assert_eq!(outbound["settings"]["port"], 8443);
        assert_eq!(outbound["settings"]["alterId"], 0);
        assert_eq!(outbound["streamSettings"]["network"], "ws");
        assert_eq!(outbound["streamSettings"]["wsSettings"]["path"], "/ray");
        assert_eq!(outbound["streamSettings"]["security"], "tls");
        assert_eq!(prepared.node_name.as_deref(), Some("Hong Kong"));
    }

    #[test]
    fn converts_trojan_grpc_link_and_defaults_to_tls() {
        let uri = "trojan://secret@trojan.example.com:443?type=grpc&serviceName=svc#Trojan%20Node";
        let prepared = prepare(uri, None, 2080, 2081).unwrap();
        let outbound = &prepared.config["outbounds"][0];

        assert_eq!(outbound["protocol"], "trojan");
        assert_eq!(outbound["settings"]["servers"][0]["password"], "secret");
        assert_eq!(outbound["streamSettings"]["security"], "tls");
        assert_eq!(
            outbound["streamSettings"]["tlsSettings"]["serverName"],
            "trojan.example.com"
        );
        assert_eq!(
            outbound["streamSettings"]["grpcSettings"]["serviceName"],
            "svc"
        );
        assert_eq!(prepared.node_name.as_deref(), Some("Trojan Node"));
    }

    #[test]
    fn converts_sip002_shadowsocks_link() {
        use base64::Engine;

        let credentials = base64::engine::general_purpose::STANDARD.encode("aes-256-gcm:pass");
        let uri = format!("ss://{credentials}@ss.example.com:8388#SS");
        let prepared = prepare(&uri, None, 2080, 2081).unwrap();
        let server = &prepared.config["outbounds"][0]["settings"]["servers"][0];

        assert_eq!(prepared.config["outbounds"][0]["protocol"], "shadowsocks");
        assert_eq!(server["address"], "ss.example.com");
        assert_eq!(server["port"], 8388);
        assert_eq!(server["method"], "aes-256-gcm");
        assert_eq!(server["password"], "pass");
    }

    #[test]
    fn passes_a_full_xray_config_through_and_reads_existing_inbound_ports() {
        let config = json!({
            "inbounds": [{"protocol": "socks", "port": 1080}],
            "outbounds": [{"protocol": "freedom", "tag": "direct"}]
        });

        let prepared = prepare(&config.to_string(), None, 2080, 2081).unwrap();

        assert_eq!(prepared.socks_port, Some(1080));
        assert_eq!(prepared.config["inbounds"], config["inbounds"]);
        assert_eq!(prepared.config["outbounds"], config["outbounds"]);
    }

    #[test]
    fn test_configs_rebind_full_config_inbounds_away_from_fixed_ports() {
        let config = json!({
            "inbounds": [
                {"protocol": "socks", "port": 1080, "listen": "0.0.0.0"},
                {"protocol": "dokodemo-door", "port": 10085, "tag": "api"}
            ],
            "outbounds": [{"protocol": "freedom", "tag": "direct"}]
        });

        let prepared = prepare_for_test(
            &config.to_string(),
            None,
            2080,
            2081,
            &XraySettings::default(),
        )
        .unwrap();
        let inbounds = prepared.config["inbounds"].as_array().unwrap();

        assert_eq!(prepared.socks_port, Some(2080));
        assert_eq!(inbounds[0]["protocol"], "socks");
        assert_eq!(inbounds[0]["port"], 2080);
        assert_eq!(inbounds[0]["listen"], "127.0.0.1");
        assert_eq!(inbounds[1]["tag"], "api");
        assert_ne!(inbounds[1]["port"], 10085);
        assert_eq!(inbounds[2]["protocol"], "http");
        assert_eq!(inbounds[2]["port"], 2081);
    }

    #[test]
    fn adds_local_inbounds_to_an_xray_outbound_only_config() {
        let config = json!({
            "outbounds": [{"protocol": "vless", "tag": "proxy"}]
        });

        let prepared = prepare(&config.to_string(), None, 2080, 2081).unwrap();
        let inbounds = prepared.config["inbounds"].as_array().unwrap();

        assert_eq!(inbounds.len(), 2);
        assert_eq!(inbounds[0]["protocol"], "socks");
        assert_eq!(inbounds[0]["port"], 2080);
        assert_eq!(inbounds[1]["protocol"], "http");
        assert_eq!(inbounds[1]["port"], 2081);
        assert_eq!(prepared.http_port, Some(2081));
    }

    #[test]
    fn lan_inbounds_listen_on_all_interfaces_without_credentials() {
        let settings = XraySettings {
            lan_enabled: true,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            Some((2090, 2091)),
            None,
            &settings,
        )
        .unwrap();
        let inbounds = prepared.config["inbounds"].as_array().unwrap();

        assert_eq!(inbounds.len(), 4);
        // The loopback pair used by the system proxy and probes is unchanged.
        assert_eq!(inbounds[0]["tag"], "cloak-socks-in");
        assert_eq!(inbounds[0]["listen"], "127.0.0.1");
        assert_eq!(inbounds[0]["settings"]["auth"], "noauth");
        assert!(inbounds[0]["settings"].get("accounts").is_none());
        assert_eq!(inbounds[1]["tag"], "cloak-http-in");
        assert_eq!(inbounds[1]["listen"], "127.0.0.1");

        assert_eq!(inbounds[2]["tag"], "cloak-socks-lan");
        assert_eq!(inbounds[2]["protocol"], "socks");
        assert_eq!(inbounds[2]["listen"], "0.0.0.0");
        assert_eq!(inbounds[2]["port"], 2090);
        assert_eq!(inbounds[2]["settings"]["auth"], "noauth");
        assert!(inbounds[2]["settings"].get("accounts").is_none());

        assert_eq!(inbounds[3]["tag"], "cloak-http-lan");
        assert_eq!(inbounds[3]["protocol"], "http");
        assert_eq!(inbounds[3]["listen"], "0.0.0.0");
        assert_eq!(inbounds[3]["port"], 2091);
        assert!(inbounds[3]["settings"].get("accounts").is_none());

        assert_eq!(prepared.lan_socks_port, Some(2090));
        assert_eq!(prepared.lan_http_port, Some(2091));
    }

    #[test]
    fn lan_credentials_only_apply_to_the_lan_inbounds() {
        let settings = XraySettings {
            lan_enabled: true,
            lan_username: "alice".to_string(),
            lan_password: "s3cret".to_string(),
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            Some((2090, 2091)),
            None,
            &settings,
        )
        .unwrap();
        let inbounds = prepared.config["inbounds"].as_array().unwrap();

        let socks_lan = &inbounds[2];
        assert_eq!(socks_lan["settings"]["auth"], "password");
        assert_eq!(
            socks_lan["settings"]["accounts"],
            json!([{"user": "alice", "pass": "s3cret"}])
        );
        let http_lan = &inbounds[3];
        assert_eq!(
            http_lan["settings"]["accounts"],
            json!([{"user": "alice", "pass": "s3cret"}])
        );

        // Local applications never see the password.
        assert_eq!(inbounds[0]["settings"]["auth"], "noauth");
        assert!(inbounds[0]["settings"].get("accounts").is_none());
        assert!(inbounds[1]["settings"].get("accounts").is_none());
    }

    #[test]
    fn lan_inbounds_are_added_to_full_configs_without_touching_their_own() {
        let config = json!({
            "inbounds": [{
                "tag": "subscription-socks",
                "protocol": "socks",
                "port": 1080,
                "settings": {"auth": "noauth"}
            }],
            "outbounds": [{"protocol": "freedom", "tag": "direct"}]
        });
        let settings = XraySettings {
            lan_enabled: true,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            &config.to_string(),
            None,
            2080,
            2081,
            Some((2090, 2091)),
            None,
            &settings,
        )
        .unwrap();
        let inbounds = prepared.config["inbounds"].as_array().unwrap();

        assert_eq!(inbounds.len(), 3);
        assert_eq!(inbounds[0]["tag"], "subscription-socks");
        assert_eq!(inbounds[0]["port"], 1080);
        assert_eq!(inbounds[1]["tag"], "cloak-socks-lan");
        assert_eq!(inbounds[2]["tag"], "cloak-http-lan");
        // The reported local ports keep pointing at the subscription's own
        // inbound, not at the LAN pair.
        assert_eq!(prepared.socks_port, Some(1080));
    }

    #[test]
    fn rejects_protocols_xray_does_not_support() {
        let error =
            prepare("hysteria2://secret@hy.example.com:443#HY", None, 2080, 2081).unwrap_err();
        assert!(error.contains("not supported"));
    }

    #[test]
    fn rejects_clash_yaml_subscriptions_with_a_clear_message() {
        let error = prepare(
            "proxies:\n  - name: node-a\n    type: vless\n",
            None,
            2080,
            2081,
        )
        .unwrap_err();
        assert!(error.contains("Clash YAML"));
    }

    #[test]
    fn decodes_base64_encoded_uri_lists() {
        use base64::Engine;

        let encoded = base64::engine::general_purpose::STANDARD.encode(
            "vless://id@a.example:443?security=none#A\nvless://id@b.example:443?security=none#B",
        );
        let prepared = prepare(&encoded, None, 2080, 2081).unwrap();

        assert_eq!(
            prepared.config["outbounds"][0]["settings"]["address"],
            "a.example"
        );
    }

    #[test]
    fn geo_routing_uses_the_managed_databases() {
        let routing = geo_routing(&XraySettings::default(), true, true, false);

        assert_eq!(routing["domainStrategy"], "AsIs");
        // Ads are blocked before the direct rules by default.
        assert_eq!(
            routing["rules"][0]["domain"],
            json!(["geosite:category-ads-all"])
        );
        assert_eq!(routing["rules"][0]["outboundTag"], "block");
        assert_eq!(
            routing["rules"][1]["domain"],
            json!(["geosite:private", "geosite:cn"])
        );
        assert_eq!(routing["rules"][1]["outboundTag"], "direct");
        assert_eq!(
            routing["rules"][2]["ip"],
            json!(["geoip:private", "geoip:cn"])
        );
        assert_eq!(routing["rules"][2]["outboundTag"], "direct");
    }

    #[test]
    fn geo_routing_skips_databases_that_are_not_downloaded() {
        let routing = geo_routing(&XraySettings::default(), false, false, false);
        assert_eq!(routing["rules"], json!([]));

        // A partial download is still usable: Xray must not see a reference
        // to a database that does not exist. Ads are blocked whenever geosite
        // is present because that rule ships by default.
        let only_geosite = geo_routing(&XraySettings::default(), true, false, false);
        let rules = only_geosite["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["outboundTag"], "block");
        assert_eq!(rules[0]["domain"], json!(["geosite:category-ads-all"]));
        assert_eq!(rules[1]["domain"], json!(["geosite:private", "geosite:cn"]));
        assert!(rules[1].get("ip").is_none());

        let only_geoip = geo_routing(&XraySettings::default(), false, true, false);
        let rules = only_geoip["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["ip"], json!(["geoip:private", "geoip:cn"]));
        assert!(rules[0].get("domain").is_none());
    }

    #[test]
    fn geo_routing_respects_the_route_toggles() {
        let settings = XraySettings {
            bypass_cn: false,
            bypass_private: false,
            block_ads: false,
            ..XraySettings::default()
        };
        let routing = geo_routing(&settings, true, true, false);
        assert_eq!(routing["rules"], json!([]));

        let only_private = XraySettings {
            bypass_cn: false,
            block_ads: false,
            ..XraySettings::default()
        };
        let routing = geo_routing(&only_private, true, true, false);
        let rules = routing["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["domain"], json!(["geosite:private"]));
        assert_eq!(rules[1]["ip"], json!(["geoip:private"]));
    }

    #[test]
    fn geo_routing_blocks_ads_before_bypassing_china() {
        let settings = XraySettings {
            block_ads: true,
            ..XraySettings::default()
        };
        let routing = geo_routing(&settings, true, true, false);
        let rules = routing["rules"].as_array().unwrap();

        assert_eq!(rules[0]["outboundTag"], "block");
        assert_eq!(rules[0]["domain"], json!(["geosite:category-ads-all"]));
        assert_eq!(rules[1]["outboundTag"], "direct");
    }

    #[test]
    fn custom_bypass_entries_become_direct_rules_without_geo_files() {
        let settings = XraySettings {
            bypass_cn: false,
            bypass_private: false,
            bypass_list: "example.com\n*.example.org\n10.0.0.0/8\ngeoip:private\n# comment\n"
                .to_string(),
            ..XraySettings::default()
        };
        let routing = geo_routing(&settings, false, false, false);
        let rules = routing["rules"].as_array().unwrap();

        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["outboundTag"], "direct");
        assert_eq!(
            rules[0]["domain"],
            json!(["domain:example.com", "domain:example.org"])
        );
        assert_eq!(rules[1]["outboundTag"], "direct");
        assert_eq!(rules[1]["ip"], json!(["10.0.0.0/8", "geoip:private"]));
    }

    #[test]
    fn blocking_quic_comes_before_the_bypass_rules() {
        let settings = XraySettings {
            block_quic: true,
            block_ads: false,
            ..XraySettings::default()
        };
        let routing = geo_routing(&settings, true, true, false);
        let rules = routing["rules"].as_array().unwrap();

        assert_eq!(rules[0]["outboundTag"], "block");
        assert_eq!(rules[0]["network"], "udp");
        assert_eq!(rules[0]["port"], 443);
        assert_eq!(rules[1]["outboundTag"], "direct");
    }

    #[test]
    fn outbound_rules_run_before_the_bypass_rules() {
        let settings = XraySettings {
            outbound_rules: "example.com block\n10.0.0.0/8 direct\ntrusted.example proxy\n"
                .to_string(),
            bypass_list: "example.com".to_string(),
            ..XraySettings::default()
        };
        let routing = geo_routing(&settings, false, false, false);
        let rules = routing["rules"].as_array().unwrap();

        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0]["domain"], json!(["domain:example.com"]));
        assert_eq!(rules[0]["outboundTag"], "block");
        assert_eq!(rules[1]["ip"], json!(["10.0.0.0/8"]));
        assert_eq!(rules[1]["outboundTag"], "direct");
        assert_eq!(rules[2]["domain"], json!(["domain:trusted.example"]));
        assert_eq!(rules[2]["outboundTag"], "proxy");
        // The custom bypass list still runs after the user's own rules.
        assert_eq!(rules[3]["outboundTag"], "direct");
    }

    #[test]
    fn proxy_outbound_rules_use_the_balancer_in_hot_switch_configs() {
        let settings = XraySettings {
            outbound_rules: "trusted.example proxy".to_string(),
            ..XraySettings::default()
        };
        let routing = geo_routing(&settings, false, false, true);
        let rule = &routing["rules"][0];

        assert_eq!(rule["domain"], json!(["domain:trusted.example"]));
        assert_eq!(rule["balancerTag"], HOT_SWITCH_BALANCER);
        assert!(rule.get("outboundTag").is_none());
    }

    #[test]
    fn sniffing_is_added_to_the_proxy_inbounds() {
        let prepared =
            prepare("vless://id@a.example:443?security=none#A", None, 2080, 2081).unwrap();
        let inbounds = prepared.config["inbounds"].as_array().unwrap();

        assert_eq!(
            inbounds[0]["sniffing"],
            json!({
                "enabled": true,
                "destOverride": ["http", "tls", "quic"],
                "metadataOnly": false
            })
        );
        assert_eq!(inbounds[1]["sniffing"]["enabled"], true);
    }

    #[test]
    fn sniffing_can_be_disabled_but_fake_dns_keeps_it_required() {
        let settings = XraySettings {
            sniffing_enabled: false,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();
        let inbounds = prepared.config["inbounds"].as_array().unwrap();
        assert!(inbounds[0].get("sniffing").is_none());
        assert!(inbounds[1].get("sniffing").is_none());

        let fake_dns = XraySettings {
            sniffing_enabled: false,
            sniff_http: false,
            sniff_tls: false,
            sniff_quic: false,
            tun_enabled: true,
            fake_dns_enabled: true,
            ..XraySettings::default()
        };
        let tun = tun_inbound(&fake_dns);
        assert_eq!(tun["sniffing"]["enabled"], true);
        assert_eq!(tun["sniffing"]["destOverride"], json!(["fakedns"]));
    }

    #[test]
    fn sniff_route_only_is_forwarded_to_the_inbounds() {
        let settings = XraySettings {
            sniff_route_only: true,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();

        assert_eq!(
            prepared.config["inbounds"][0]["sniffing"]["routeOnly"],
            true
        );
    }

    #[test]
    fn fragment_chains_every_node_through_the_fragment_outbound() {
        let settings = XraySettings {
            fragment_enabled: true,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=tls#A\nvless://id@b.example:443?security=tls#B",
            None,
            2080,
            2081,
            None,
            Some(10085),
            &settings,
        )
        .unwrap();
        let outbounds = prepared.config["outbounds"].as_array().unwrap();

        assert_eq!(outbounds[0]["tag"], "cloak-node-0");
        assert_eq!(
            outbounds[0]["streamSettings"]["sockopt"]["dialerProxy"],
            FRAGMENT_TAG
        );
        assert_eq!(
            outbounds[1]["streamSettings"]["sockopt"]["dialerProxy"],
            FRAGMENT_TAG
        );
        // Direct/blackhole are never fragmented.
        assert!(outbounds
            .iter()
            .filter(|outbound| outbound["tag"] == "direct" || outbound["tag"] == "block")
            .all(|outbound| outbound.get("streamSettings").is_none()));

        let fragment = outbounds.last().unwrap();
        assert_eq!(fragment["tag"], FRAGMENT_TAG);
        assert_eq!(fragment["protocol"], "freedom");
        assert_eq!(
            fragment["settings"]["fragment"],
            json!({"packets": "tlshello", "length": "100-200", "interval": "10-20"})
        );
    }

    #[test]
    fn fragment_is_absent_unless_enabled() {
        let settings = XraySettings {
            fragment_enabled: false,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();
        let outbounds = prepared.config["outbounds"].as_array().unwrap();

        assert!(outbounds
            .iter()
            .all(|outbound| outbound["tag"] != FRAGMENT_TAG));
        assert!(outbounds.iter().all(|outbound| outbound
            .pointer("/streamSettings/sockopt/dialerProxy")
            .is_none()));
    }

    #[test]
    fn local_and_remote_dns_split_bypassed_from_proxied_domains() {
        let settings = XraySettings {
            local_dns: "223.5.5.5".to_string(),
            remote_dns: "1.1.1.1".to_string(),
            bypass_list: "example.com".to_string(),
            ..XraySettings::default()
        };
        let dns = dns_config(&settings, false, &[]).unwrap();
        let servers = dns["servers"].as_array().unwrap();

        assert_eq!(servers[0]["address"], "223.5.5.5");
        assert_eq!(servers[0]["domains"], json!(["domain:example.com"]));
        assert_eq!(servers[0]["skipFallback"], true);
        assert_eq!(servers[1], "1.1.1.1");
        // Everything else goes through the remote resolver, so the system
        // resolver must not be a fallback for it.
        assert!(!servers.iter().any(|server| server == "localhost"));
    }

    #[test]
    fn remote_dns_alone_answers_every_query() {
        let settings = XraySettings {
            remote_dns: "1.1.1.1".to_string(),
            bypass_cn: false,
            bypass_private: false,
            ..XraySettings::default()
        };
        let dns = dns_config(&settings, true, &[]).unwrap();

        assert_eq!(dns["servers"], json!(["1.1.1.1"]));
    }

    #[test]
    fn fake_dns_takes_over_proxied_domains_instead_of_remote_dns() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            remote_dns: "1.1.1.1".to_string(),
            ..XraySettings::default()
        };
        let dns = dns_config(&settings, true, &[]).unwrap();
        let servers = dns["servers"].as_array().unwrap();

        assert!(servers.iter().any(|server| server == "fakedns"));
        assert!(!servers.iter().any(|server| server == "1.1.1.1"));
    }

    #[test]
    fn fake_dns_avoids_the_system_resolver_in_its_dns_config() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        let dns = dns_config(&settings, true, &[]).unwrap();
        let servers = dns["servers"].as_array().unwrap();

        // Xray's takeover points system DNS at the TUN gateway. A localhost
        // server would resolve back into the tunnel, so Xray refuses to start;
        // both the scoped resolver and the fallback must be explicit.
        assert_eq!(servers[0]["address"], "223.5.5.5");
        assert!(servers.iter().all(|server| server != "localhost"));
        assert_eq!(servers.last().unwrap(), "223.5.5.5");
    }

    #[test]
    fn fake_dns_takeover_uses_the_gateway_neighbour() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            tun_gateway: "10.0.0.1/16".to_string(),
            ..XraySettings::default()
        };

        assert_eq!(
            fake_dns_takeover(&settings),
            if cfg!(target_os = "linux") {
                Some(("cloak0".to_string(), "10.0.0.2".to_string()))
            } else {
                None
            }
        );
    }

    #[test]
    fn a_local_dns_inside_the_tun_is_not_used_as_the_bypass_resolver() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "10.0.0.2".to_string(),
            ..XraySettings::default()
        };

        // 10.0.0.2 is the takeover target for a 10.0.0.1/16 gateway; using it
        // as the scoped resolver would route back into the tunnel.
        assert!(fake_dns_dns_server(&settings).is_none_or(|server| server != "10.0.0.2"));

        let dns = dns_config(&settings, true, &[]).unwrap();
        let servers = dns["servers"].as_array().unwrap();
        assert!(servers
            .iter()
            .all(|server| server["address"] != "10.0.0.2" && server != "10.0.0.2"));
    }

    #[test]
    fn dns_servers_that_need_a_system_lookup_are_rejected_for_takeover() {
        assert!(dns_server_needs_no_system_lookup("223.5.5.5"));
        assert!(dns_server_needs_no_system_lookup("223.5.5.5:5353"));
        assert!(dns_server_needs_no_system_lookup("tcp://8.8.8.8"));
        assert!(dns_server_needs_no_system_lookup(
            "https://1.1.1.1/dns-query"
        ));
        assert!(dns_server_needs_no_system_lookup("[2001:db8::1]:53"));
        assert!(!dns_server_needs_no_system_lookup("localhost"));
        assert!(!dns_server_needs_no_system_lookup("dns.google:853"));
        assert!(!dns_server_needs_no_system_lookup(
            "https://dns.google/dns-query"
        ));
    }

    #[test]
    fn fake_dns_resolves_proxy_server_hostnames_locally() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        let domains = vec!["node.example".to_string()];
        let dns = dns_config(&settings, true, &domains).unwrap();
        let servers = dns["servers"].as_array().unwrap();

        assert!(servers[0]["domains"]
            .as_array()
            .unwrap()
            .iter()
            .any(|domain| domain == "full:node.example"));
    }

    #[test]
    fn proxy_outbounds_report_their_server_hostnames() {
        let outbounds = vec![
            json!({"protocol": "vless", "settings": {"vnext": [{"address": "node.example"}]}}),
            json!({"protocol": "trojan", "settings": {"servers": [{"address": "198.51.100.7"}]}}),
            json!({"protocol": "socks", "settings": {"servers": [{"address": "proxy.example"}]}}),
            json!({"protocol": "freedom", "settings": {}}),
        ];

        assert_eq!(
            outbound_server_domains(&outbounds),
            vec!["node.example".to_string(), "proxy.example".to_string()]
        );
    }

    #[test]
    fn nameserver_lines_are_parsed_and_scoped_addresses_are_ignored() {
        assert_eq!(
            nameserver_addresses("# managed\nnameserver 127.0.0.53\nnameserver fe80::1%2\n"),
            vec![IpAddr::V4(Ipv4Addr::new(127, 0, 0, 53))]
        );
        assert!(nameserver_addresses("search example.com\n").is_empty());
    }

    #[test]
    fn settings_control_the_log_level_and_multiplexing() {
        let settings = XraySettings {
            log_level: "debug".to_string(),
            mux_enabled: true,
            mux_concurrency: 16,
            mux_xudp_concurrency: 32,
            mux_proxy_udp443: "skip".to_string(),
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();
        let outbound = &prepared.config["outbounds"][0];

        assert_eq!(prepared.config["log"]["loglevel"], "debug");
        assert_eq!(outbound["mux"]["enabled"], true);
        assert_eq!(outbound["mux"]["concurrency"], 16);
        assert_eq!(outbound["mux"]["xudpConcurrency"], 32);
        assert_eq!(outbound["mux"]["xudpProxyUDP443"], "skip");
    }

    #[test]
    fn disabled_xudp_leaves_it_out_of_the_mux_settings() {
        let settings = XraySettings {
            mux_enabled: true,
            mux_xudp_concurrency: 0,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();
        let mux = &prepared.config["outbounds"][0]["mux"];

        assert_eq!(mux["enabled"], true);
        assert!(mux.get("xudpConcurrency").is_none());
        assert!(mux.get("xudpProxyUDP443").is_none());
    }

    #[test]
    fn disabled_mux_is_not_added_to_the_outbound() {
        let prepared =
            prepare("vless://id@a.example:443?security=none#A", None, 2080, 2081).unwrap();
        assert!(prepared.config["outbounds"][0].get("mux").is_none());
    }

    #[test]
    fn full_configs_receive_the_configured_log_level() {
        let config = json!({
            "outbounds": [{"protocol": "freedom", "tag": "direct"}]
        });
        let settings = XraySettings {
            log_level: "error".to_string(),
            ..XraySettings::default()
        };

        let prepared =
            prepare_with_settings(&config.to_string(), None, 2080, 2081, None, None, &settings)
                .unwrap();
        assert_eq!(prepared.config["log"]["loglevel"], "error");
        // The subscription's own routing stays untouched.
        assert!(prepared.config.get("routing").is_none());
    }

    #[test]
    fn stats_are_added_to_full_configs_without_dropping_their_policy() {
        let config = json!({
            "outbounds": [{"protocol": "freedom", "tag": "direct"}],
            "policy": {
                "levels": {"0": {"handshake": 4}},
                "system": {"statsInboundUplink": false}
            }
        });

        let prepared = prepare_with_settings(
            &config.to_string(),
            None,
            2080,
            2081,
            None,
            Some(10085),
            &XraySettings::default(),
        )
        .unwrap();
        let policy = &prepared.config["policy"];

        assert_eq!(prepared.config["stats"], json!({}));
        assert_eq!(policy["levels"]["0"]["handshake"], 4);
        assert_eq!(policy["system"]["statsInboundUplink"], true);
        assert_eq!(policy["system"]["statsInboundDownlink"], true);
    }

    #[test]
    fn generated_configs_route_through_the_geo_rules() {
        let prepared =
            prepare("vless://id@a.example:443?security=none#A", None, 2080, 2081).unwrap();

        assert_eq!(prepared.config["routing"]["domainStrategy"], "AsIs");
        assert!(prepared.config["routing"]["rules"].is_array());
    }

    #[test]
    fn ipv6_can_be_disabled_for_dns_queries() {
        let settings = XraySettings {
            ipv6_enabled: false,
            ..XraySettings::default()
        };
        let dns = dns_config(&settings, true, &[]).unwrap();
        assert_eq!(dns["queryStrategy"], "UseIPv4");
        assert_eq!(dns["servers"], json!(["localhost"]));

        // Nothing to configure with IPv6 on, no local DNS, no FakeDNS and no
        // system hosts.
        let plain = XraySettings {
            fake_dns_enabled: false,
            dns_use_system_hosts: false,
            ..XraySettings::default()
        };
        assert!(dns_config(&plain, true, &[]).is_none());
    }

    #[test]
    fn local_dns_serves_bypassed_domains() {
        let settings = XraySettings {
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        let dns = dns_config(&settings, true, &[]).unwrap();
        let servers = dns["servers"].as_array().unwrap();

        assert_eq!(servers[0]["address"], "223.5.5.5");
        assert_eq!(
            servers[0]["domains"],
            json!(["geosite:private", "geosite:cn"])
        );
        assert_eq!(servers[0]["skipFallback"], true);
        assert_eq!(servers[1], "localhost");
    }

    #[test]
    fn fake_dns_requires_tun_and_uses_both_address_pools() {
        let without_tun = XraySettings {
            fake_dns_enabled: true,
            dns_use_system_hosts: false,
            ..XraySettings::default()
        };
        assert!(fake_dns_config(&without_tun).is_none());
        // FakeDNS alone changes nothing, so no DNS section is emitted.
        assert!(dns_config(&without_tun, true, &[]).is_none());

        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            ..XraySettings::default()
        };
        let fake_dns = fake_dns_config(&settings).unwrap();
        assert_eq!(fake_dns[0]["ipPool"], "198.18.0.0/15");
        assert_eq!(fake_dns[1]["ipPool"], "2001:2::/48");

        let dns = dns_config(&settings, true, &[]).unwrap();
        assert!(dns["servers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|server| server == "fakedns"));

        let routing = geo_routing(&settings, true, true, false);
        assert_eq!(routing["domainStrategy"], "AsIs");
        assert_eq!(routing["rules"][0]["outboundTag"], "dns-out");
        assert_eq!(routing["rules"][0]["port"], 53);
    }

    #[test]
    fn fake_dns_uses_a_single_pool_when_ipv6_is_disabled() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            ipv6_enabled: false,
            ..XraySettings::default()
        };
        let fake_dns = fake_dns_config(&settings).unwrap();
        assert_eq!(fake_dns["ipPool"], "198.18.0.0/15");
        assert_eq!(
            dns_config(&settings, true, &[]).unwrap()["queryStrategy"],
            "UseIPv4"
        );
    }

    #[test]
    fn tun_inbound_contains_gateway_routes_and_sniffing() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            ..XraySettings::default()
        };
        let inbound = tun_inbound(&settings);

        assert_eq!(inbound["protocol"], "tun");
        assert_eq!(inbound["settings"]["name"], "cloak0");
        assert_eq!(
            inbound["settings"]["gateway"],
            json!(["10.0.0.1/16", "fc00::1/64"])
        );
        assert_eq!(
            inbound["settings"]["autoSystemRoutingTable"],
            json!(["0.0.0.0/1", "128.0.0.0/1", "::/1", "8000::/1"])
        );
        assert_eq!(inbound["settings"]["autoOutboundsInterface"], "auto");
        assert_eq!(inbound["sniffing"]["enabled"], true);
        assert!(inbound["sniffing"]["destOverride"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sniffer| sniffer == "fakedns"));
    }

    #[test]
    fn the_tun_dns_field_keeps_the_windows_local_dns() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        let inbound = tun_inbound(&settings);

        assert_eq!(inbound["settings"]["dns"], json!(["223.5.5.5"]));
        // The system resolver is configured by the app, not by Xray; asking
        // Xray for a takeover would block on systemd-resolved authorization
        // (and on the revert at shutdown).
        assert!(inbound["settings"].get("autoSystemDnsToGateway").is_none());
    }

    #[test]
    fn fake_dns_takeover_is_only_returned_for_active_fake_dns() {
        let fake = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        assert_eq!(
            fake_dns_takeover(&fake).is_some(),
            cfg!(target_os = "linux")
        );

        let no_fake_dns = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: false,
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        assert!(fake_dns_takeover(&no_fake_dns).is_none());

        let no_tun = XraySettings {
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        assert!(fake_dns_takeover(&no_tun).is_none());
    }

    #[test]
    fn ipv6_disabled_removes_tun_ipv6_gateway_and_route() {
        let settings = XraySettings {
            tun_enabled: true,
            ipv6_enabled: false,
            ..XraySettings::default()
        };
        let inbound = tun_inbound(&settings);

        assert_eq!(inbound["settings"]["gateway"], json!(["10.0.0.1/16"]));
        assert_eq!(
            inbound["settings"]["autoSystemRoutingTable"],
            json!(["0.0.0.0/1", "128.0.0.0/1"])
        );
    }

    #[test]
    fn non_strict_routing_uses_single_default_routes() {
        let settings = XraySettings {
            tun_enabled: true,
            tun_strict_route: false,
            ..XraySettings::default()
        };
        let inbound = tun_inbound(&settings);

        assert_eq!(
            inbound["settings"]["autoSystemRoutingTable"],
            json!(["0.0.0.0/0", "::/0"])
        );
    }

    #[test]
    fn strict_routing_needs_auto_route_to_be_effective() {
        let settings = XraySettings {
            tun_enabled: true,
            tun_auto_route: false,
            tun_strict_route: true,
            ..XraySettings::default()
        };
        let inbound = tun_inbound(&settings);

        assert!(inbound["settings"].get("autoSystemRoutingTable").is_none());
        assert!(inbound["settings"].get("autoOutboundsInterface").is_none());
    }

    #[test]
    fn tun_mode_adds_the_inbound_outbound_and_dns_hijack() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();

        assert!(prepared.config["inbounds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|inbound| inbound["protocol"] == "tun"));
        assert!(prepared.config["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|outbound| outbound["protocol"] == "dns"));
        assert_eq!(
            prepared.config["routing"]["rules"][0]["outboundTag"],
            "dns-out"
        );
        assert!(prepared.config["fakedns"].is_array());
        assert_eq!(prepared.config["dns"]["queryStrategy"], "UseIP");
    }

    #[test]
    fn test_cores_do_not_load_geo_databases() {
        let prepared = prepare_for_test(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            &XraySettings {
                // These are exactly the options that would pull the geo
                // databases into a temporary core.
                bypass_cn: true,
                bypass_private: true,
                block_ads: true,
                remote_dns: "8.8.8.8".to_string(),
                tun_enabled: true,
                ..XraySettings::default()
            },
        )
        .unwrap();

        assert_eq!(prepared.config["routing"]["rules"], json!([]));
        assert_eq!(prepared.config["routing"]["domainStrategy"], "AsIs");
        assert!(prepared.config.get("dns").is_none());
    }

    #[test]
    fn test_cores_use_the_transport_settings_that_decide_usability() {
        let settings = XraySettings {
            mux_enabled: true,
            mux_concurrency: 16,
            mux_xudp_concurrency: 16,
            fragment_enabled: true,
            ..XraySettings::default()
        };
        let prepared =
            prepare_for_test("vless://id@a.example:443#A", None, 2080, 2081, &settings).unwrap();
        let outbounds = prepared.config["outbounds"].as_array().unwrap();
        let proxy = outbounds
            .iter()
            .find(|outbound| outbound["protocol"] == "vless")
            .unwrap();

        // A server that rejects mux makes the node unusable in the real core,
        // so the test core has to send mux too.
        assert_eq!(proxy["mux"]["enabled"], json!(true));
        assert_eq!(proxy["mux"]["concurrency"], json!(16));
        assert_eq!(
            proxy["streamSettings"]["sockopt"]["dialerProxy"],
            json!(FRAGMENT_TAG)
        );
        assert!(outbounds
            .iter()
            .any(|outbound| outbound["tag"] == FRAGMENT_TAG));
    }

    #[test]
    fn test_cores_skip_mux_and_fragment_when_disabled() {
        let settings = XraySettings {
            fragment_enabled: false,
            ..XraySettings::default()
        };
        let prepared =
            prepare_for_test("vless://id@a.example:443#A", None, 2080, 2081, &settings).unwrap();
        let outbounds = prepared.config["outbounds"].as_array().unwrap();
        let proxy = outbounds
            .iter()
            .find(|outbound| outbound["protocol"] == "vless")
            .unwrap();

        assert!(proxy.get("mux").is_none());
        // The test core still binds its dial to the physical interface so a
        // running TUN cannot capture it, but no fragment dialer is added.
        assert!(proxy["streamSettings"]
            .get("sockopt")
            .and_then(|sockopt| sockopt.get("dialerProxy"))
            .is_none());
        assert!(!outbounds
            .iter()
            .any(|outbound| outbound["tag"] == FRAGMENT_TAG));
    }

    #[test]
    fn legacy_vnext_outbounds_in_full_configs_are_flattened() {
        let config = json!({
            "inbounds": [{"protocol": "socks", "port": 1080}],
            "outbounds": [
                {
                    "protocol": "vless",
                    "tag": "vless",
                    "settings": {"vnext": [{
                        "address": "v.example",
                        "port": 443,
                        "users": [{
                            "id": "uuid-1",
                            "encryption": "none",
                            "flow": "xtls-rprx-vision"
                        }]
                    }]}
                },
                {
                    "protocol": "vmess",
                    "tag": "vmess",
                    "settings": {"vnext": [{
                        "address": "m.example",
                        "port": 8443,
                        "users": [{"id": "uuid-2", "alterId": 0, "security": "auto"}]
                    }]}
                },
                {
                    "protocol": "vless",
                    "tag": "multi",
                    "settings": {"vnext": [
                        {"address": "a.example", "port": 443, "users": [{"id": "a", "encryption": "none"}]},
                        {"address": "b.example", "port": 443, "users": [{"id": "b", "encryption": "none"}]}
                    ]}
                }
            ]
        });

        let prepared = prepare_test_config(config, 2080, 2081, &XraySettings::default()).unwrap();
        let outbounds = prepared.config["outbounds"].as_array().unwrap();
        let find = |tag: &str| {
            outbounds
                .iter()
                .find(|outbound| outbound["tag"] == tag)
                .unwrap()
        };

        let vless = find("vless");
        assert_eq!(vless["settings"]["address"], "v.example");
        assert_eq!(vless["settings"]["port"], 443);
        assert_eq!(vless["settings"]["id"], "uuid-1");
        assert_eq!(vless["settings"]["flow"], "xtls-rprx-vision");
        assert_eq!(vless["settings"]["encryption"], "none");
        assert!(vless["settings"].get("vnext").is_none());

        let vmess = find("vmess");
        assert_eq!(vmess["settings"]["address"], "m.example");
        assert_eq!(vmess["settings"]["port"], 8443);
        assert_eq!(vmess["settings"]["id"], "uuid-2");
        assert_eq!(vmess["settings"]["alterId"], 0);
        assert!(vmess["settings"].get("vnext").is_none());

        // A multi-endpoint outbound cannot be flattened without losing a node.
        let multi = find("multi");
        assert_eq!(multi["settings"]["vnext"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn full_config_test_cores_keep_the_users_mux_and_fragment_options() {
        let config = json!({
            "inbounds": [{"protocol": "socks", "port": 1080}],
            "outbounds": [{
                "protocol": "vless",
                "tag": "proxy",
                "settings": {"vnext": [{"address": "a.example", "port": 443}]}
            }]
        });
        let settings = XraySettings {
            mux_enabled: true,
            fragment_enabled: true,
            ..XraySettings::default()
        };

        let prepared = prepare_for_test(&config.to_string(), None, 2080, 2081, &settings).unwrap();
        let outbounds = prepared.config["outbounds"].as_array().unwrap();
        let proxy = outbounds
            .iter()
            .find(|outbound| outbound["tag"] == "proxy")
            .unwrap();

        assert!(proxy.get("mux").is_some());
        assert_eq!(
            proxy["streamSettings"]["sockopt"]["dialerProxy"],
            FRAGMENT_TAG
        );
        assert!(outbounds
            .iter()
            .any(|outbound| outbound["tag"] == FRAGMENT_TAG));
    }

    #[test]
    fn fake_dns_scopes_a_generated_node_hostname_to_the_real_resolver() {
        let settings = XraySettings {
            tun_enabled: true,
            fake_dns_enabled: true,
            local_dns: "223.5.5.5".to_string(),
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@node.example:443?security=tls#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();
        let servers = prepared.config["dns"]["servers"].as_array().unwrap();

        assert!(servers[0]["domains"]
            .as_array()
            .unwrap()
            .iter()
            .any(|domain| domain == "full:node.example"));
        // The node host must not reach the fakedns server.
        assert_eq!(servers[0]["skipFallback"], true);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tun_split_routes_are_not_mistaken_for_the_default_route() {
        let routes =
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
cloak0\t00000000\t00000000\t0001\t0\t0\t1\t00000080\t0\t0\t0\n\
wlo1\t00000000\t010AA8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
cloak0\t00000080\t00000000\t0001\t0\t0\t1\t00000080\t0\t0\t0\n";
        assert_eq!(
            default_outbound_interface_from(routes).as_deref(),
            Some("wlo1")
        );
    }

    #[test]
    fn test_cores_bind_their_dial_to_the_default_interface() {
        let Some(interface) = default_outbound_interface() else {
            // No default route in this environment; nothing to bind.
            return;
        };
        let mut prepared = prepare_for_test(
            "vless://id@a.example:443#A",
            None,
            2080,
            2081,
            &XraySettings::default(),
        )
        .unwrap();
        bind_test_outbounds(&mut prepared.config);
        let proxy = prepared.config["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|outbound| outbound["protocol"] == "vless")
            .unwrap();

        assert_eq!(
            proxy["streamSettings"]["sockopt"]["interface"],
            json!(interface)
        );
    }

    #[test]
    fn test_cores_bind_the_fragment_dialer_too() {
        let Some(interface) = default_outbound_interface() else {
            return;
        };
        let settings = XraySettings {
            fragment_enabled: true,
            ..XraySettings::default()
        };
        let mut prepared =
            prepare_for_test("vless://id@a.example:443#A", None, 2080, 2081, &settings).unwrap();
        bind_test_outbounds(&mut prepared.config);
        let fragment = prepared.config["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|outbound| outbound["tag"] == FRAGMENT_TAG)
            .unwrap();

        assert_eq!(
            fragment["streamSettings"]["sockopt"]["interface"],
            json!(interface)
        );
    }

    #[test]
    fn dns_responses_are_parsed_for_test_node_resolution() {
        let mut response = vec![
            0x12, 0x34, // id
            0x81, 0x80, // response, recursion available
            0x00, 0x01, // questions
            0x00, 0x01, // answers
            0x00, 0x00, 0x00, 0x00, // authority, additional
        ];
        // Question: node.example A IN
        response.extend_from_slice(&[
            4, b'n', b'o', b'd', b'e', 7, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0,
        ]);
        response.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]);
        // Answer: pointer to the question name, A IN, TTL 60, 203.0.113.7
        response.extend_from_slice(&[
            0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 203, 0, 113, 7,
        ]);

        assert_eq!(
            parse_dns_response(&response, 0x1234, 1),
            Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)))
        );
        // A mismatched transaction id is ignored.
        assert_eq!(parse_dns_response(&response, 0x9999, 1), None);
    }

    #[test]
    fn only_direct_dns_upstreams_are_queried_for_test_nodes() {
        assert!(upstream_is_direct("192.168.10.1"));
        assert!(upstream_is_direct("127.0.0.1"));
        assert!(upstream_is_direct("fd00::1"));
        assert!(!upstream_is_direct("8.8.8.8"));
        assert!(!upstream_is_direct("2001:4860:4860::8888"));
    }

    #[test]
    fn system_hosts_dns_option_is_written() {
        let settings = XraySettings {
            dns_use_system_hosts: true,
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();

        assert_eq!(prepared.config["dns"]["useSystemHosts"], true);
    }

    #[test]
    fn dialer_sockopt_options_are_written() {
        let settings = XraySettings {
            sockopt_tcp_fast_open: true,
            sockopt_tcpcongestion: "bbr".to_string(),
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();

        let outbound = &prepared.config["outbounds"][0];
        assert_eq!(outbound["streamSettings"]["sockopt"]["tcpFastOpen"], true);
        assert_eq!(
            outbound["streamSettings"]["sockopt"]["tcpcongestion"],
            "bbr"
        );
        assert!(outbound["streamSettings"]["sockopt"]
            .get("happyEyeballs")
            .is_none());
    }

    #[test]
    fn expanded_routing_matchers_are_written() {
        let settings = XraySettings {
            outbound_rules: "process:firefox direct\n\
                             port:443 proxy\n\
                             network:udp block\n\
                             sourceIP:10.0.0.0/8 direct\n\
                             localPort:1080 proxy\n\
                             protocol:tls,http proxy\n\
                             inboundTag:cloak-socks-in direct\n\
                             user:alice@example.com block\n\
                             vlessRoute:1-3 direct"
                .to_string(),
            ..XraySettings::default()
        };
        let prepared = prepare_with_settings(
            "vless://id@a.example:443?security=none#A",
            None,
            2080,
            2081,
            None,
            None,
            &settings,
        )
        .unwrap();
        let rules = prepared.config["routing"]["rules"].as_array().unwrap();

        let find = |needle: &str| {
            rules
                .iter()
                .find(|rule| rule.get(needle).is_some())
                .unwrap_or_else(|| panic!("missing {needle} rule"))
        };
        assert_eq!(find("process")["process"][0], "firefox");
        assert_eq!(find("port")["port"], "443");
        assert_eq!(find("network")["network"], "udp");
        assert_eq!(find("sourceIP")["sourceIP"][0], "10.0.0.0/8");
        assert_eq!(find("localPort")["localPort"], "1080");
        assert_eq!(find("protocol")["protocol"][0], "tls");
        assert_eq!(find("protocol")["protocol"][1], "http");
        assert_eq!(find("inboundTag")["inboundTag"][0], "cloak-socks-in");
        assert_eq!(find("user")["user"][0], "alice@example.com");
        assert_eq!(find("vlessRoute")["vlessRoute"], "1-3");
    }
}
