use super::database::Database;
use std::net::IpAddr;

pub const DEFAULT_LOG_LEVEL: &str = "warning";
pub const LOG_LEVELS: &[&str] = &["warning", "info", "debug", "error", "none"];

pub const DEFAULT_DOMAIN_STRATEGY: &str = "AsIs";
pub const DOMAIN_STRATEGIES: &[&str] = &["AsIs", "IPIfNonMatch", "IPOnDemand"];

/// Common public resolvers offered as shortcuts for the remote DNS field.
pub const REMOTE_DNS_PRESETS: &[(&str, &str)] = &[
    ("Cloudflare", "1.1.1.1"),
    ("Cloudflare DoH", "https://1.1.1.1/dns-query"),
    ("Google", "8.8.8.8"),
    ("Quad9", "9.9.9.9"),
    ("AdGuard", "94.140.14.14"),
];

pub const DEFAULT_MUX_CONCURRENCY: u16 = 8;
pub const MUX_CONCURRENCY_OPTIONS: &[u16] = &[1, 2, 4, 8, 16, 32];
/// XUDP multiplexes UDP sessions over an existing mux connection. Xray
/// defaults to 16; 0 turns XUDP off.
pub const DEFAULT_MUX_XUDP_CONCURRENCY: u16 = 16;
pub const MUX_XUDP_CONCURRENCY_OPTIONS: &[u16] = &[0, 8, 16, 32, 64];
pub const DEFAULT_MUX_PROXY_UDP443: &str = "reject";
pub const MUX_PROXY_UDP443_OPTIONS: &[&str] = &["reject", "allow", "skip"];

/// Loopback ports of the local SOCKS/HTTP inbounds. The system proxy points
/// here, so they must match what the user expects to configure elsewhere.
pub const DEFAULT_LOCAL_SOCKS_PORT: u16 = 2080;
pub const DEFAULT_LOCAL_HTTP_PORT: u16 = 2081;

pub const DEFAULT_FAKE_DNS_POOL: &str = "198.18.0.0/15";
pub const FAKE_DNS_POOL_SIZE_OPTIONS: &[u32] = &[1024, 4096, 16384, 32768, 65535];
pub const DEFAULT_FAKE_DNS_POOL_SIZE: u32 = 65535;
/// IPv6 fake addresses. Used alongside the IPv4 pool when IPv6 is enabled.
pub const DEFAULT_FAKE_DNS_IPV6_POOL: &str = "2001:2::/48";

/// Fragment defaults: split the TLS ClientHello like a normal browser does,
/// which is what most anti-DPI setups use.
pub const DEFAULT_FRAGMENT_PACKETS: &str = "tlshello";
pub const DEFAULT_FRAGMENT_LENGTH: &str = "100-200";
pub const DEFAULT_FRAGMENT_INTERVAL: &str = "10-20";

pub const DEFAULT_TUN_NAME: &str = "cloak0";
pub const DEFAULT_TUN_MTU: u32 = 1500;
pub const TUN_MTU_OPTIONS: &[u32] = &[1280, 1380, 1420, 1500, 9000];
pub const DEFAULT_TUN_GATEWAY: &str = "10.0.0.1/16";
pub const TUN_IPV6_GATEWAY: &str = "fc00::1/64";
pub const DEFAULT_TUN_STRICT_ROUTE: bool = true;
pub const DEFAULT_TUN_STACK: &str = "mixed";
pub const TCP_CONGESTION_OPTIONS: &[&str] = &["", "bbr", "cubic", "reno"];
/// Network stack implementations a core may support. Xray's TUN currently has
/// one built-in stack, so the value is stored for cores that can switch.
pub const TUN_STACKS: &[&str] = &["system", "gvisor", "mixed"];

/// Default ports for the LAN inbounds. The loopback inbounds keep the core's
/// normal ports, so local applications and the system proxy never need the LAN
/// credentials.
pub const DEFAULT_LAN_SOCKS_PORT: u16 = 2090;
pub const DEFAULT_LAN_HTTP_PORT: u16 = 2091;

const KEY_LOG_LEVEL: &str = "xray_log_level";
const KEY_DOMAIN_STRATEGY: &str = "xray_domain_strategy";
const KEY_BYPASS_CN: &str = "xray_bypass_cn";
const KEY_BYPASS_PRIVATE: &str = "xray_bypass_private";
const KEY_BLOCK_ADS: &str = "xray_block_ads";
const KEY_BLOCK_QUIC: &str = "xray_block_quic";
/// Custom domains/IPs that bypass the proxy, one entry per line.
const KEY_BYPASS_LIST: &str = "xray_bypass_list";
const KEY_OUTBOUND_RULES: &str = "xray_outbound_rules";
const KEY_SNIFFING_ENABLED: &str = "xray_sniffing_enabled";
const KEY_SNIFF_HTTP: &str = "xray_sniff_http";
const KEY_SNIFF_TLS: &str = "xray_sniff_tls";
const KEY_SNIFF_QUIC: &str = "xray_sniff_quic";
const KEY_SNIFF_ROUTE_ONLY: &str = "xray_sniff_route_only";
const KEY_FRAGMENT_ENABLED: &str = "xray_fragment_enabled";
const KEY_FRAGMENT_PACKETS: &str = "xray_fragment_packets";
const KEY_FRAGMENT_LENGTH: &str = "xray_fragment_length";
const KEY_FRAGMENT_INTERVAL: &str = "xray_fragment_interval";
const KEY_MUX_ENABLED: &str = "xray_mux_enabled";
const KEY_MUX_CONCURRENCY: &str = "xray_mux_concurrency";
const KEY_MUX_XUDP_CONCURRENCY: &str = "xray_mux_xudp_concurrency";
const KEY_MUX_PROXY_UDP443: &str = "xray_mux_proxy_udp443";
const KEY_LOCAL_SOCKS_PORT: &str = "xray_local_socks_port";
const KEY_LOCAL_HTTP_PORT: &str = "xray_local_http_port";
const KEY_DYNAMIC_LOCAL_PORTS: &str = "xray_dynamic_local_ports";
const KEY_IPV6_ENABLED: &str = "xray_ipv6_enabled";
const KEY_LOCAL_DNS: &str = "xray_local_dns";
const KEY_REMOTE_DNS: &str = "xray_remote_dns";
const KEY_FAKE_DNS_ENABLED: &str = "xray_fake_dns_enabled";
const KEY_FAKE_DNS_POOL: &str = "xray_fake_dns_pool";
const KEY_FAKE_DNS_POOL_SIZE: &str = "xray_fake_dns_pool_size";
const KEY_TUN_ENABLED: &str = "xray_tun_enabled";
const KEY_TUN_NAME: &str = "xray_tun_name";
const KEY_TUN_MTU: &str = "xray_tun_mtu";
const KEY_TUN_GATEWAY: &str = "xray_tun_gateway";
const KEY_TUN_AUTO_ROUTE: &str = "xray_tun_auto_route";
const KEY_TUN_STRICT_ROUTE: &str = "xray_tun_strict_route";
const KEY_TUN_STACK: &str = "xray_tun_stack";
const KEY_DNS_USE_SYSTEM_HOSTS: &str = "xray_dns_use_system_hosts";
const KEY_SOCKOPT_TCP_FAST_OPEN: &str = "xray_sockopt_tcp_fast_open";
const KEY_SOCKOPT_TCP_CONGESTION: &str = "xray_sockopt_tcp_congestion";
const KEY_LAN_ENABLED: &str = "xray_lan_enabled";
const KEY_LAN_USERNAME: &str = "xray_lan_username";
const KEY_LAN_PASSWORD: &str = "xray_lan_password";
/// Restart a running Xray core after the desktop session is unlocked. Some
/// Debian/GNOME sessions leave the core's TUN/routing state broken after a
/// lock; this is an opt-in recovery, off by default.
const KEY_RESTART_ON_UNLOCK: &str = "xray_restart_on_unlock";

/// User-facing options that feed into every Xray config generated by the app.
///
/// The values live in SQLite (`app_settings`) so a change survives a restart,
/// and the running core is restarted with the new config when one is active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XraySettings {
    pub log_level: String,
    pub domain_strategy: String,
    /// Route mainland-China domains and addresses directly.
    pub bypass_cn: bool,
    /// Route private/LAN destinations directly.
    pub bypass_private: bool,
    /// Send `geosite:category-ads-all` to the blackhole outbound.
    pub block_ads: bool,
    /// Send UDP 443 to the blackhole outbound so QUIC-capable apps fall back
    /// to TCP and their traffic is routed like every other connection.
    pub block_quic: bool,
    /// Custom domains/IPs routed direct, one entry per line. Accepts plain
    /// domains, `*.domain`, CIDRs, and Xray rule prefixes.
    pub bypass_list: String,
    /// User-defined outbound rules, one `<domain-or-ip> <direct|proxy|block>`
    /// per line. They run before the automatic bypass rules, so they can
    /// override them.
    pub outbound_rules: String,
    /// Inspect proxied connections to recover the hostname from HTTP/TLS/QUIC
    /// handshakes, so domain rules also match apps that connect by IP.
    pub sniffing_enabled: bool,
    pub sniff_http: bool,
    pub sniff_tls: bool,
    pub sniff_quic: bool,
    /// Use the sniffed hostname only for routing and keep connecting to the
    /// original address.
    pub sniff_route_only: bool,
    /// Split the TLS ClientHello sent to the node into fragments (anti-DPI).
    pub fragment_enabled: bool,
    /// `tlshello` or a packet range such as `1-3`.
    pub fragment_packets: String,
    /// Bytes per fragment, e.g. `100-200`.
    pub fragment_length: String,
    /// Delay between fragments in milliseconds, e.g. `10-20`.
    pub fragment_interval: String,
    pub mux_enabled: bool,
    pub mux_concurrency: u16,
    /// UDP sessions multiplexed over one mux connection. 0 disables XUDP.
    pub mux_xudp_concurrency: u16,
    /// What to do with QUIC (UDP 443) attempts on a mux connection:
    /// `reject`, `allow`, or `skip` (bypass mux for that session).
    pub mux_proxy_udp443: String,
    /// Loopback SOCKS inbound port, also used for the system proxy.
    pub local_socks_port: u16,
    /// Loopback HTTP inbound port, also used for the system proxy.
    pub local_http_port: u16,
    /// Pick fresh random loopback ports on every core start instead of the
    /// preferred fixed ports above.
    pub dynamic_local_ports: bool,
    /// Allow AAAA queries and add IPv6 addresses/routes to TUN.
    pub ipv6_enabled: bool,
    /// Resolver used for direct (China/private) domains. Empty means the
    /// system resolver.
    pub local_dns: String,
    /// Resolver used for proxied domains. Its queries are routed through the
    /// proxy, so the answer comes from the exit's region. Empty means the
    /// system resolver.
    pub remote_dns: String,
    pub fake_dns_enabled: bool,
    /// IPv4 CIDR used by FakeDNS.
    pub fake_dns_ip_pool: String,
    pub fake_dns_pool_size: u32,
    pub tun_enabled: bool,
    pub tun_name: String,
    pub tun_mtu: u32,
    /// IPv4 address prefix assigned to the TUN interface.
    pub tun_gateway: String,
    pub tun_auto_route: bool,
    /// Use split default routes so existing routes cannot win over the TUN.
    pub tun_strict_route: bool,
    /// Network stack implementation for cores that support choosing one.
    pub tun_stack: String,
    /// Append the system hosts file to Xray's DNS answers.
    pub dns_use_system_hosts: bool,
    /// TCP Fast Open on outbound sockets.
    pub sockopt_tcp_fast_open: bool,
    /// Linux TCP congestion control, e.g. `bbr`.
    pub sockopt_tcpcongestion: String,
    /// Expose the proxy to the local network on dedicated SOCKS/HTTP ports.
    pub lan_enabled: bool,
    /// Credentials for the LAN inbounds. Both empty means no authentication.
    pub lan_username: String,
    pub lan_password: String,
    /// Restart the running core when the desktop session is unlocked, to
    /// recover from a lock screen that broke Xray's TUN/routing state.
    pub restart_on_unlock: bool,
}

impl Default for XraySettings {
    fn default() -> Self {
        Self {
            log_level: DEFAULT_LOG_LEVEL.to_string(),
            domain_strategy: DEFAULT_DOMAIN_STRATEGY.to_string(),
            bypass_cn: true,
            bypass_private: true,
            block_ads: true,
            block_quic: false,
            bypass_list: String::new(),
            outbound_rules: String::new(),
            sniffing_enabled: true,
            sniff_http: true,
            sniff_tls: true,
            sniff_quic: true,
            sniff_route_only: false,
            fragment_enabled: true,
            fragment_packets: DEFAULT_FRAGMENT_PACKETS.to_string(),
            fragment_length: DEFAULT_FRAGMENT_LENGTH.to_string(),
            fragment_interval: DEFAULT_FRAGMENT_INTERVAL.to_string(),
            mux_enabled: false,
            mux_concurrency: DEFAULT_MUX_CONCURRENCY,
            mux_xudp_concurrency: DEFAULT_MUX_XUDP_CONCURRENCY,
            mux_proxy_udp443: DEFAULT_MUX_PROXY_UDP443.to_string(),
            local_socks_port: DEFAULT_LOCAL_SOCKS_PORT,
            local_http_port: DEFAULT_LOCAL_HTTP_PORT,
            dynamic_local_ports: true,
            ipv6_enabled: true,
            local_dns: String::new(),
            remote_dns: String::new(),
            fake_dns_enabled: true,
            fake_dns_ip_pool: DEFAULT_FAKE_DNS_POOL.to_string(),
            fake_dns_pool_size: DEFAULT_FAKE_DNS_POOL_SIZE,
            tun_enabled: false,
            tun_name: DEFAULT_TUN_NAME.to_string(),
            tun_mtu: DEFAULT_TUN_MTU,
            tun_gateway: DEFAULT_TUN_GATEWAY.to_string(),
            tun_auto_route: true,
            tun_strict_route: DEFAULT_TUN_STRICT_ROUTE,
            tun_stack: DEFAULT_TUN_STACK.to_string(),
            dns_use_system_hosts: true,
            sockopt_tcp_fast_open: true,
            sockopt_tcpcongestion: "bbr".to_string(),
            lan_enabled: false,
            lan_username: String::new(),
            lan_password: String::new(),
            restart_on_unlock: false,
        }
    }
}

impl XraySettings {
    pub fn load(database: &Database) -> Self {
        Self::from_values(|key| database.get_setting(key).ok().flatten())
    }

    /// Checks the values that would make Xray refuse to start.
    pub fn validate(&self) -> Result<(), String> {
        if !LOG_LEVELS.contains(&self.log_level.as_str()) {
            return Err(format!("Unknown Xray log level: {}", self.log_level));
        }
        if !DOMAIN_STRATEGIES.contains(&self.domain_strategy.as_str()) {
            return Err(format!(
                "Unknown Xray domain strategy: {}",
                self.domain_strategy
            ));
        }
        if !(1..=1024).contains(&self.mux_concurrency) {
            return Err("Mux concurrency must be between 1 and 1024.".to_string());
        }
        if self.mux_xudp_concurrency > 1024 {
            return Err("XUDP concurrency must be between 0 and 1024.".to_string());
        }
        if !MUX_PROXY_UDP443_OPTIONS.contains(&self.mux_proxy_udp443.as_str()) {
            return Err(format!(
                "Unknown XUDP UDP 443 policy: {}",
                self.mux_proxy_udp443
            ));
        }
        if self.local_socks_port == 0 || self.local_http_port == 0 {
            return Err("The local SOCKS and HTTP ports must be between 1 and 65535.".to_string());
        }
        if self.local_socks_port == self.local_http_port {
            return Err("The local SOCKS and HTTP ports must differ.".to_string());
        }
        if self.local_dns.chars().any(char::is_whitespace) {
            return Err("Local DNS must not contain spaces.".to_string());
        }
        if !self.local_dns.trim().is_empty() && !is_dns_server_address(self.local_dns.trim()) {
            return Err(
                "Local DNS must be an IP address, IP:port, or a DNS URL such as https://1.1.1.1/dns-query."
                    .to_string(),
            );
        }
        if self.remote_dns.chars().any(char::is_whitespace) {
            return Err("Remote DNS must not contain spaces.".to_string());
        }
        if !self.remote_dns.trim().is_empty() && !is_dns_server_address(self.remote_dns.trim()) {
            return Err(
                "Remote DNS must be an IP address, IP:port, or a DNS URL such as https://1.1.1.1/dns-query."
                    .to_string(),
            );
        }
        if !TCP_CONGESTION_OPTIONS.contains(&self.sockopt_tcpcongestion.as_str()) {
            return Err(format!(
                "Unknown TCP congestion control: {}",
                self.sockopt_tcpcongestion
            ));
        }
        validate_bypass_list(&self.bypass_list)?;
        validate_outbound_rules(&self.outbound_rules)?;
        if self.fragment_enabled {
            if !is_fragment_packets(self.fragment_packets.trim()) {
                return Err(
                    "Fragment packets must be `tlshello` or a range such as 1-3.".to_string(),
                );
            }
            if fragment_range(self.fragment_length.trim(), 1).is_none() {
                return Err(
                    "Fragment length must be a byte count or range such as 100-200.".to_string(),
                );
            }
            if fragment_range(self.fragment_interval.trim(), 0).is_none() {
                return Err(
                    "Fragment interval must be a millisecond count or range such as 10-20."
                        .to_string(),
                );
            }
        }
        if self.fake_dns_enabled {
            let Some(prefix) = ipv4_cidr(&self.fake_dns_ip_pool) else {
                return Err(
                    "The FakeDNS pool must be an IPv4 CIDR such as 198.18.0.0/15.".to_string(),
                );
            };
            if self.fake_dns_pool_size == 0 {
                return Err("The FakeDNS pool size must be greater than zero.".to_string());
            }
            // Xray refuses to start when the cache mapping limit is larger than
            // the pool itself.
            let capacity = 1_u64 << (32 - u32::from(prefix));
            if u64::from(self.fake_dns_pool_size) > capacity {
                return Err(format!(
                    "The FakeDNS pool size must not exceed the {} addresses in {}.",
                    capacity, self.fake_dns_ip_pool
                ));
            }
        }
        if self.tun_enabled {
            if ipv4_cidr(&self.tun_gateway).is_none() {
                return Err("The TUN gateway must be an IPv4 CIDR such as 10.0.0.1/16.".to_string());
            }
            if !(576..=9000).contains(&self.tun_mtu) {
                return Err("The TUN MTU must be between 576 and 9000.".to_string());
            }
            let name = self.tun_name.trim();
            if !name.is_empty()
                && (name.len() > 15
                    || !name.chars().all(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
                    }))
            {
                return Err(
                    "The TUN interface name must be at most 15 characters and use only letters, digits, `_`, `-` or `.`."
                        .to_string(),
                );
            }
            if !TUN_STACKS.contains(&self.tun_stack.as_str()) {
                return Err(format!("Unknown TUN stack: {}", self.tun_stack));
            }
        }
        Ok(())
    }

    /// Credentials for the LAN inbounds, or `None` when they are open.
    ///
    /// A half-filled pair is treated as no authentication so typing a username
    /// before its password never blocks saving the rest of the settings.
    pub fn lan_account(&self) -> Option<(&str, &str)> {
        let username = self.lan_username.trim();
        if username.is_empty() || self.lan_password.is_empty() {
            return None;
        }
        Some((username, self.lan_password.as_str()))
    }

    /// Whether moving from `self` to `next` changes the config a running core
    /// was started with.
    pub fn requires_core_restart(&self, next: &Self) -> bool {
        // `tun_stack` is stored for the UI but Xray's TUN has a single built-in
        // stack; changing it must not restart a working core.
        let mut current = self.clone();
        current.tun_stack = next.tun_stack.clone();
        // The unlock-recovery preference is applied by the app, not by the
        // generated core config, so toggling it must not restart the core.
        current.restart_on_unlock = next.restart_on_unlock;
        current != *next
    }

    /// Persists every option. All keys are written on each change so the UI and
    /// the generated config never disagree about a partially saved state.
    pub fn save(&self, database: &Database) -> Result<(), String> {
        self.validate()?;

        let entries: Vec<(&str, String)> = vec![
            (KEY_LOG_LEVEL, self.log_level.clone()),
            (KEY_DOMAIN_STRATEGY, self.domain_strategy.clone()),
            (KEY_BYPASS_CN, bool_value(self.bypass_cn)),
            (KEY_BYPASS_PRIVATE, bool_value(self.bypass_private)),
            (KEY_BLOCK_ADS, bool_value(self.block_ads)),
            (KEY_BLOCK_QUIC, bool_value(self.block_quic)),
            (KEY_BYPASS_LIST, self.bypass_list.clone()),
            (KEY_OUTBOUND_RULES, self.outbound_rules.clone()),
            (KEY_SNIFFING_ENABLED, bool_value(self.sniffing_enabled)),
            (KEY_SNIFF_HTTP, bool_value(self.sniff_http)),
            (KEY_SNIFF_TLS, bool_value(self.sniff_tls)),
            (KEY_SNIFF_QUIC, bool_value(self.sniff_quic)),
            (KEY_SNIFF_ROUTE_ONLY, bool_value(self.sniff_route_only)),
            (KEY_FRAGMENT_ENABLED, bool_value(self.fragment_enabled)),
            (KEY_FRAGMENT_PACKETS, self.fragment_packets.clone()),
            (KEY_FRAGMENT_LENGTH, self.fragment_length.clone()),
            (KEY_FRAGMENT_INTERVAL, self.fragment_interval.clone()),
            (KEY_MUX_ENABLED, bool_value(self.mux_enabled)),
            (KEY_MUX_CONCURRENCY, self.mux_concurrency.to_string()),
            (
                KEY_MUX_XUDP_CONCURRENCY,
                self.mux_xudp_concurrency.to_string(),
            ),
            (KEY_MUX_PROXY_UDP443, self.mux_proxy_udp443.clone()),
            (KEY_LOCAL_SOCKS_PORT, self.local_socks_port.to_string()),
            (KEY_LOCAL_HTTP_PORT, self.local_http_port.to_string()),
            (
                KEY_DYNAMIC_LOCAL_PORTS,
                bool_value(self.dynamic_local_ports),
            ),
            (KEY_IPV6_ENABLED, bool_value(self.ipv6_enabled)),
            (KEY_LOCAL_DNS, self.local_dns.clone()),
            (KEY_REMOTE_DNS, self.remote_dns.clone()),
            (KEY_FAKE_DNS_ENABLED, bool_value(self.fake_dns_enabled)),
            (KEY_FAKE_DNS_POOL, self.fake_dns_ip_pool.clone()),
            (KEY_FAKE_DNS_POOL_SIZE, self.fake_dns_pool_size.to_string()),
            (KEY_TUN_ENABLED, bool_value(self.tun_enabled)),
            (KEY_TUN_NAME, self.tun_name.clone()),
            (KEY_TUN_MTU, self.tun_mtu.to_string()),
            (KEY_TUN_GATEWAY, self.tun_gateway.clone()),
            (KEY_TUN_AUTO_ROUTE, bool_value(self.tun_auto_route)),
            (KEY_TUN_STRICT_ROUTE, bool_value(self.tun_strict_route)),
            (KEY_TUN_STACK, self.tun_stack.clone()),
            (
                KEY_DNS_USE_SYSTEM_HOSTS,
                bool_value(self.dns_use_system_hosts),
            ),
            (
                KEY_SOCKOPT_TCP_FAST_OPEN,
                bool_value(self.sockopt_tcp_fast_open),
            ),
            (
                KEY_SOCKOPT_TCP_CONGESTION,
                self.sockopt_tcpcongestion.clone(),
            ),
            (KEY_LAN_ENABLED, bool_value(self.lan_enabled)),
            (KEY_LAN_USERNAME, self.lan_username.clone()),
            (KEY_LAN_PASSWORD, self.lan_password.clone()),
            (KEY_RESTART_ON_UNLOCK, bool_value(self.restart_on_unlock)),
        ];

        for (key, value) in entries {
            database
                .set_setting(key, &value)
                .map_err(|error| format!("Could not save Xray settings: {error}"))?;
        }
        Ok(())
    }

    fn from_values(mut lookup: impl FnMut(&str) -> Option<String>) -> Self {
        let defaults = Self::default();

        let log_level = lookup(KEY_LOG_LEVEL)
            .filter(|value| is_known(value, LOG_LEVELS))
            .unwrap_or(defaults.log_level);
        let domain_strategy = lookup(KEY_DOMAIN_STRATEGY)
            .filter(|value| is_known(value, DOMAIN_STRATEGIES))
            .unwrap_or(defaults.domain_strategy);
        let bypass_cn = parse_bool(lookup(KEY_BYPASS_CN), defaults.bypass_cn);
        let bypass_private = parse_bool(lookup(KEY_BYPASS_PRIVATE), defaults.bypass_private);
        let block_ads = parse_bool(lookup(KEY_BLOCK_ADS), defaults.block_ads);
        let block_quic = parse_bool(lookup(KEY_BLOCK_QUIC), defaults.block_quic);
        let bypass_list = lookup(KEY_BYPASS_LIST).unwrap_or_default();
        let outbound_rules = lookup(KEY_OUTBOUND_RULES).unwrap_or_default();
        let sniffing_enabled = parse_bool(lookup(KEY_SNIFFING_ENABLED), defaults.sniffing_enabled);
        let sniff_http = parse_bool(lookup(KEY_SNIFF_HTTP), defaults.sniff_http);
        let sniff_tls = parse_bool(lookup(KEY_SNIFF_TLS), defaults.sniff_tls);
        let sniff_quic = parse_bool(lookup(KEY_SNIFF_QUIC), defaults.sniff_quic);
        let sniff_route_only = parse_bool(lookup(KEY_SNIFF_ROUTE_ONLY), defaults.sniff_route_only);
        let fragment_enabled = parse_bool(lookup(KEY_FRAGMENT_ENABLED), defaults.fragment_enabled);
        let fragment_packets = lookup(KEY_FRAGMENT_PACKETS)
            .map(|value| value.trim().to_string())
            .filter(|value| is_fragment_packets(value))
            .unwrap_or(defaults.fragment_packets);
        let fragment_length = lookup(KEY_FRAGMENT_LENGTH)
            .map(|value| value.trim().to_string())
            .filter(|value| fragment_range(value, 1).is_some())
            .unwrap_or(defaults.fragment_length);
        let fragment_interval = lookup(KEY_FRAGMENT_INTERVAL)
            .map(|value| value.trim().to_string())
            .filter(|value| fragment_range(value, 0).is_some())
            .unwrap_or(defaults.fragment_interval);
        let mux_enabled = parse_bool(lookup(KEY_MUX_ENABLED), defaults.mux_enabled);
        let mux_concurrency = lookup(KEY_MUX_CONCURRENCY)
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|value| (1..=1024).contains(value))
            .unwrap_or(defaults.mux_concurrency);
        let mux_xudp_concurrency = lookup(KEY_MUX_XUDP_CONCURRENCY)
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|value| *value <= 1024)
            .unwrap_or(defaults.mux_xudp_concurrency);
        let mux_proxy_udp443 = lookup(KEY_MUX_PROXY_UDP443)
            .filter(|value| is_known(value, MUX_PROXY_UDP443_OPTIONS))
            .unwrap_or(defaults.mux_proxy_udp443);
        let local_socks_port = lookup(KEY_LOCAL_SOCKS_PORT)
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|value| *value != 0)
            .unwrap_or(defaults.local_socks_port);
        let local_http_port = lookup(KEY_LOCAL_HTTP_PORT)
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|value| *value != 0 && *value != local_socks_port)
            .unwrap_or_else(|| {
                // The stored value was invalid or collided with SOCKS; use the
                // default unless it collides too, in which case pick a
                // neighbouring port so the pair is always valid.
                if defaults.local_http_port != local_socks_port {
                    defaults.local_http_port
                } else if local_socks_port < u16::MAX {
                    local_socks_port + 1
                } else {
                    local_socks_port - 1
                }
            });
        let dynamic_local_ports = parse_bool(
            lookup(KEY_DYNAMIC_LOCAL_PORTS),
            defaults.dynamic_local_ports,
        );
        let ipv6_enabled = parse_bool(lookup(KEY_IPV6_ENABLED), defaults.ipv6_enabled);
        let local_dns = lookup(KEY_LOCAL_DNS)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.chars().any(char::is_whitespace))
            .unwrap_or_default();
        let remote_dns = lookup(KEY_REMOTE_DNS)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.chars().any(char::is_whitespace))
            .unwrap_or_default();
        let fake_dns_enabled = parse_bool(lookup(KEY_FAKE_DNS_ENABLED), defaults.fake_dns_enabled);
        let fake_dns_ip_pool = lookup(KEY_FAKE_DNS_POOL)
            .filter(|value| ipv4_cidr(value).is_some())
            .unwrap_or(defaults.fake_dns_ip_pool);
        let fake_dns_pool_size = lookup(KEY_FAKE_DNS_POOL_SIZE)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|value| (1..=1_000_000).contains(value))
            .unwrap_or(defaults.fake_dns_pool_size);
        let tun_enabled = parse_bool(lookup(KEY_TUN_ENABLED), defaults.tun_enabled);
        let tun_name = lookup(KEY_TUN_NAME)
            .map(|value| value.trim().to_string())
            .filter(|value| {
                value.is_empty()
                    || (value.len() <= 15
                        && value.chars().all(|character| {
                            character.is_ascii_alphanumeric()
                                || matches!(character, '_' | '-' | '.')
                        }))
            })
            .unwrap_or(defaults.tun_name);
        let tun_mtu = lookup(KEY_TUN_MTU)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|value| (576..=9000).contains(value))
            .unwrap_or(defaults.tun_mtu);
        let tun_gateway = lookup(KEY_TUN_GATEWAY)
            .filter(|value| ipv4_cidr(value).is_some())
            .unwrap_or(defaults.tun_gateway);
        let tun_auto_route = parse_bool(lookup(KEY_TUN_AUTO_ROUTE), defaults.tun_auto_route);
        let tun_strict_route = parse_bool(lookup(KEY_TUN_STRICT_ROUTE), defaults.tun_strict_route);
        let tun_stack = lookup(KEY_TUN_STACK)
            .filter(|value| is_known(value, TUN_STACKS))
            .unwrap_or(defaults.tun_stack);
        let dns_use_system_hosts = parse_bool(
            lookup(KEY_DNS_USE_SYSTEM_HOSTS),
            defaults.dns_use_system_hosts,
        );
        let sockopt_tcp_fast_open = parse_bool(
            lookup(KEY_SOCKOPT_TCP_FAST_OPEN),
            defaults.sockopt_tcp_fast_open,
        );
        let sockopt_tcpcongestion = lookup(KEY_SOCKOPT_TCP_CONGESTION)
            .filter(|value| is_known(value, TCP_CONGESTION_OPTIONS))
            .unwrap_or(defaults.sockopt_tcpcongestion);
        let lan_enabled = parse_bool(lookup(KEY_LAN_ENABLED), defaults.lan_enabled);
        let lan_username = lookup(KEY_LAN_USERNAME)
            .map(|value| value.trim().to_string())
            .unwrap_or_default();
        let lan_password = lookup(KEY_LAN_PASSWORD).unwrap_or_default();
        let restart_on_unlock =
            parse_bool(lookup(KEY_RESTART_ON_UNLOCK), defaults.restart_on_unlock);

        Self {
            log_level,
            domain_strategy,
            bypass_cn,
            bypass_private,
            block_ads,
            block_quic,
            bypass_list,
            outbound_rules,
            sniffing_enabled,
            sniff_http,
            sniff_tls,
            sniff_quic,
            sniff_route_only,
            fragment_enabled,
            fragment_packets,
            fragment_length,
            fragment_interval,
            mux_enabled,
            mux_concurrency,
            mux_xudp_concurrency,
            mux_proxy_udp443,
            local_socks_port,
            local_http_port,
            dynamic_local_ports,
            ipv6_enabled,
            local_dns,
            remote_dns,
            fake_dns_enabled,
            fake_dns_ip_pool,
            fake_dns_pool_size,
            tun_enabled,
            tun_name,
            tun_mtu,
            tun_gateway,
            tun_auto_route,
            tun_strict_route,
            tun_stack,
            dns_use_system_hosts,
            sockopt_tcp_fast_open,
            sockopt_tcpcongestion,
            lan_enabled,
            lan_username,
            lan_password,
            restart_on_unlock,
        }
    }
}

fn is_known(value: &str, known: &[&str]) -> bool {
    known.contains(&value)
}

/// Splits a text field into non-empty, non-comment entries. Both newlines and
/// commas are accepted because routing lists are edited in text areas.
pub fn split_list(value: &str) -> Vec<String> {
    value
        .split([',', '\n', '\r'])
        .map(str::trim)
        .filter(|entry| !entry.is_empty() && !entry.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

fn is_ip_entry(entry: &str) -> bool {
    let entry = entry.strip_prefix('!').unwrap_or(entry);
    entry == "*"
        || entry.starts_with("geoip:")
        || matches!(classify_bypass_entry(entry), Some(BypassEntry::Ip(_)))
}

fn bool_value(value: bool) -> String {
    if value { "1" } else { "0" }.to_string()
}

fn parse_bool(value: Option<String>, default: bool) -> bool {
    match value.as_deref() {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => default,
    }
}

/// Domains and IPs from the custom bypass list, split by the routing field
/// they belong to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BypassEntries {
    pub domains: Vec<String>,
    pub ips: Vec<String>,
}

/// Parses the multi-line bypass list into Xray `domain` and `ip` entries.
///
/// Blank lines and lines starting with `#` are ignored, and malformed lines
/// are skipped; [`validate_bypass_list`] reports them before the settings are
/// saved, so a stored list contains only valid entries.
pub fn bypass_entries(value: &str) -> BypassEntries {
    let mut entries = BypassEntries::default();
    for line in value.lines() {
        match classify_bypass_entry(line.trim()) {
            Some(BypassEntry::Domain(domain)) => entries.domains.push(domain),
            Some(BypassEntry::Ip(ip)) => entries.ips.push(ip),
            None => {}
        }
    }
    entries
}

/// Checks every non-comment line of the custom bypass list.
pub fn validate_bypass_list(value: &str) -> Result<(), String> {
    for (index, raw) in value.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if classify_bypass_entry(line).is_none() {
            return Err(format!(
                "Bypass list line {} is not a valid domain or IP address: {line}",
                index + 1
            ));
        }
    }
    Ok(())
}

enum BypassEntry {
    Domain(String),
    Ip(String),
}

/// The outbound a user rule sends its traffic to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboundTarget {
    Proxy,
    Direct,
    Block,
}

impl OutboundTarget {
    /// Tag of the generated outbound for this target. `proxy` is the one-node
    /// config's proxy outbound; hot-switch configs reference the balancer
    /// instead.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Proxy => "proxy",
            Self::Direct => "direct",
            Self::Block => "block",
        }
    }
}

/// Which routing field a user rule belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleMatcher {
    Domain(String),
    Ip(String),
    Process(String),
    Port(String),
    SourcePort(String),
    LocalPort(String),
    Network(String),
    SourceIp(String),
    LocalIp(String),
    InboundTag(String),
    Protocol(String),
    User(String),
    VlessRoute(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboundRule {
    pub matcher: RuleMatcher,
    pub target: OutboundTarget,
}

/// Parses `<domain-or-ip> <direct|proxy|block>` lines. Blank lines, comments
/// and malformed lines are skipped; [`validate_outbound_rules`] reports the
/// malformed ones before the settings are saved.
pub fn outbound_rules(value: &str) -> Vec<OutboundRule> {
    value.lines().filter_map(parse_outbound_rule).collect()
}

pub fn validate_outbound_rules(value: &str) -> Result<(), String> {
    for (index, raw) in value.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if parse_outbound_rule(line).is_none() {
            return Err(format!(
                "Outbound rules line {} must look like `<matcher> <direct|proxy|block>`: {line}",
                index + 1
            ));
        }
    }
    Ok(())
}

fn parse_outbound_rule(line: &str) -> Option<OutboundRule> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut parts = line.split_whitespace();
    let entry = parts.next()?;
    let target = match parts.next()?.to_ascii_lowercase().as_str() {
        "proxy" => OutboundTarget::Proxy,
        "direct" => OutboundTarget::Direct,
        "block" => OutboundTarget::Block,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    let matcher = parse_rule_matcher(entry)?;
    Some(OutboundRule { matcher, target })
}

fn parse_rule_matcher(entry: &str) -> Option<RuleMatcher> {
    if let Some(value) = entry.strip_prefix("process:") {
        return (!value.is_empty()).then(|| RuleMatcher::Process(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("port:") {
        return is_port_spec(value).then(|| RuleMatcher::Port(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("sourcePort:") {
        return is_port_spec(value).then(|| RuleMatcher::SourcePort(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("localPort:") {
        return is_port_spec(value).then(|| RuleMatcher::LocalPort(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("vlessRoute:") {
        return is_port_spec(value).then(|| RuleMatcher::VlessRoute(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("network:") {
        return matches!(value, "tcp" | "udp" | "tcp,udp")
            .then(|| RuleMatcher::Network(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("sourceIP:") {
        return is_ip_entry(value).then(|| RuleMatcher::SourceIp(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("localIP:") {
        return is_ip_entry(value).then(|| RuleMatcher::LocalIp(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("inboundTag:") {
        return (!value.is_empty()).then(|| RuleMatcher::InboundTag(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("protocol:") {
        let protocols = split_list(value);
        let valid = !protocols.is_empty()
            && protocols.iter().all(|protocol| {
                matches!(protocol.as_str(), "http" | "tls" | "quic" | "bittorrent")
            });
        return valid.then(|| RuleMatcher::Protocol(value.to_string()));
    }
    if let Some(value) = entry.strip_prefix("user:") {
        return (!value.is_empty()).then(|| RuleMatcher::User(value.to_string()));
    }
    match classify_bypass_entry(entry)? {
        BypassEntry::Domain(domain) => Some(RuleMatcher::Domain(domain)),
        BypassEntry::Ip(ip) => Some(RuleMatcher::Ip(ip)),
    }
}

/// Xray accepts a single port, `a-b`, or comma-separated mixtures.
fn is_port_spec(value: &str) -> bool {
    !value.is_empty()
        && value.split(',').all(|part| {
            let part = part.trim();
            if let Some((start, end)) = part.split_once('-') {
                matches!((start.parse::<u16>(), end.parse::<u16>()), (Ok(a), Ok(b)) if a <= b)
            } else {
                part.parse::<u16>().is_ok()
            }
        })
}

/// Xray expects either the literal `tlshello` or an inclusive packet range
/// whose first packet is at least 1.
fn is_fragment_packets(value: &str) -> bool {
    value.eq_ignore_ascii_case("tlshello") || fragment_range(value, 1).is_some()
}

/// Parses `N` or `N-M` and checks that the range is ordered and its first
/// value is at least `min_start`.
fn fragment_range(value: &str, min_start: u32) -> Option<(u32, u32)> {
    let (start, end) = match value.split_once('-') {
        Some((start, end)) => (start.parse().ok()?, end.parse().ok()?),
        None => {
            let only = value.parse().ok()?;
            (only, only)
        }
    };
    (start >= min_start && end >= start).then_some((start, end))
}

/// Turns one input line into the routing entry Xray expects.
///
/// A bare domain becomes `domain:`, which also matches its subdomains; `*.`
/// is treated the same way. Xray prefixes are passed through so `geosite:`,
/// `keyword:`, `regexp:`, etc. keep their meaning.
fn classify_bypass_entry(line: &str) -> Option<BypassEntry> {
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    for prefix in ["geosite:", "domain:", "full:", "keyword:", "regexp:"] {
        if let Some(value) = line.strip_prefix(prefix) {
            return (!value.is_empty()).then(|| BypassEntry::Domain(line.to_string()));
        }
    }
    if let Some(value) = line.strip_prefix("geoip:") {
        return (!value.is_empty()).then(|| BypassEntry::Ip(line.to_string()));
    }
    if is_ip_or_cidr(line) {
        return Some(BypassEntry::Ip(line.to_string()));
    }
    let domain = line.strip_prefix("*.").unwrap_or(line);
    let domain = domain.strip_prefix('.').unwrap_or(domain);
    is_domain_name(domain).then(|| BypassEntry::Domain(format!("domain:{domain}")))
}

fn is_ip_or_cidr(value: &str) -> bool {
    if value.parse::<IpAddr>().is_ok() {
        return true;
    }
    let Some((address, prefix)) = value.split_once('/') else {
        return false;
    };
    let Ok(address) = address.parse::<IpAddr>() else {
        return false;
    };
    let Ok(prefix) = prefix.parse::<u8>() else {
        return false;
    };
    prefix <= if address.is_ipv4() { 32 } else { 128 }
}

fn is_domain_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && !value.starts_with('.')
        && !value.ends_with('.')
        && value
            .split('.')
            .all(|label| !label.is_empty() && label.len() <= 63)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
}

/// Accepts the address forms Xray's DNS client supports: `1.1.1.1`,
/// `1.1.1.1:53`, `tcp://8.8.8.8`, `https://1.1.1.1/dns-query`, and hostnames
/// such as `dns.google:853`.
fn is_dns_server_address(value: &str) -> bool {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return false;
    }
    let address = match value.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if !matches!(
                scheme.as_str(),
                "tcp" | "udp" | "tls" | "quic" | "quic+local" | "https" | "https+local"
            ) {
                return false;
            }
            rest
        }
        None => value,
    };

    let authority = address.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }
    if authority.parse::<IpAddr>().is_ok() {
        return true;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return false;
        };
        return host.parse::<std::net::Ipv6Addr>().is_ok()
            && (tail.is_empty() || (tail.starts_with(':') && tail[1..].parse::<u16>().is_ok()));
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if port.is_some_and(|port| port.parse::<u16>().is_err()) {
        return false;
    }
    !host.is_empty() && (host.parse::<std::net::Ipv4Addr>().is_ok() || is_domain_name(host))
}

/// Returns the prefix length when `value` is a valid IPv4 CIDR.
fn ipv4_cidr(value: &str) -> Option<u8> {
    let (address, prefix) = value.trim().split_once('/')?;
    address.parse::<std::net::Ipv4Addr>().ok()?;
    let prefix = prefix.parse::<u8>().ok()?;
    (prefix <= 32).then_some(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load_from(values: &[(&str, &str)]) -> XraySettings {
        let values = values
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<HashMap<_, _>>();
        XraySettings::from_values(|key| values.get(key).cloned())
    }

    #[test]
    fn defaults_are_used_when_nothing_is_stored() {
        let settings = load_from(&[]);
        assert_eq!(settings, XraySettings::default());
        assert_eq!(settings.log_level, "warning");
        assert_eq!(settings.domain_strategy, "AsIs");
        assert!(settings.bypass_cn);
        assert!(settings.bypass_private);
        assert!(settings.block_ads);
        assert!(!settings.block_quic);
        assert!(settings.bypass_list.is_empty());
        assert!(settings.outbound_rules.is_empty());
        assert!(settings.sniffing_enabled);
        assert!(settings.sniff_http);
        assert!(settings.sniff_tls);
        assert!(settings.sniff_quic);
        assert!(!settings.sniff_route_only);
        assert!(settings.fragment_enabled);
        assert_eq!(settings.fragment_packets, "tlshello");
        assert_eq!(settings.fragment_length, "100-200");
        assert_eq!(settings.fragment_interval, "10-20");
        assert!(!settings.mux_enabled);
        assert_eq!(settings.mux_concurrency, 8);
        assert!(settings.ipv6_enabled);
        assert!(settings.dynamic_local_ports);
        assert!(settings.local_dns.is_empty());
        assert!(settings.remote_dns.is_empty());
        assert!(settings.fake_dns_enabled);
        assert_eq!(settings.fake_dns_ip_pool, "198.18.0.0/15");
        assert_eq!(settings.fake_dns_pool_size, 65535);
        assert!(!settings.tun_enabled);
        assert_eq!(settings.tun_name, "cloak0");
        assert_eq!(settings.tun_mtu, 1500);
        assert_eq!(settings.tun_gateway, "10.0.0.1/16");
        assert!(settings.tun_auto_route);
        assert!(settings.tun_strict_route);
        assert_eq!(settings.tun_stack, "mixed");
        assert!(settings.dns_use_system_hosts);
        assert!(settings.sockopt_tcp_fast_open);
        assert_eq!(settings.sockopt_tcpcongestion, "bbr");
        assert!(!settings.lan_enabled);
        assert!(settings.lan_username.is_empty());
        assert!(settings.lan_password.is_empty());
    }

    #[test]
    fn stored_values_are_parsed() {
        let settings = load_from(&[
            (KEY_LOG_LEVEL, "debug"),
            (KEY_DOMAIN_STRATEGY, "AsIs"),
            (KEY_BYPASS_CN, "0"),
            (KEY_BYPASS_PRIVATE, "0"),
            (KEY_BLOCK_ADS, "1"),
            (KEY_BLOCK_QUIC, "1"),
            (KEY_BYPASS_LIST, "example.com\n10.0.0.0/8"),
            (KEY_OUTBOUND_RULES, "example.com block"),
            (KEY_SNIFFING_ENABLED, "0"),
            (KEY_SNIFF_HTTP, "0"),
            (KEY_SNIFF_TLS, "1"),
            (KEY_SNIFF_QUIC, "0"),
            (KEY_SNIFF_ROUTE_ONLY, "1"),
            (KEY_FRAGMENT_ENABLED, "1"),
            (KEY_FRAGMENT_PACKETS, " 1-3 "),
            (KEY_FRAGMENT_LENGTH, "64-128"),
            (KEY_FRAGMENT_INTERVAL, "5"),
            (KEY_MUX_ENABLED, "1"),
            (KEY_MUX_CONCURRENCY, "16"),
            (KEY_IPV6_ENABLED, "0"),
            (KEY_LOCAL_DNS, "223.5.5.5"),
            (KEY_REMOTE_DNS, "https://1.1.1.1/dns-query"),
            (KEY_FAKE_DNS_ENABLED, "1"),
            (KEY_FAKE_DNS_POOL, "198.18.0.0/16"),
            (KEY_FAKE_DNS_POOL_SIZE, "32768"),
            (KEY_TUN_ENABLED, "1"),
            (KEY_TUN_NAME, "cloak9"),
            (KEY_TUN_MTU, "1420"),
            (KEY_TUN_GATEWAY, "10.10.0.1/16"),
            (KEY_TUN_AUTO_ROUTE, "0"),
            (KEY_TUN_STRICT_ROUTE, "0"),
            (KEY_TUN_STACK, "gvisor"),
            (KEY_LAN_ENABLED, "1"),
            (KEY_LAN_USERNAME, "  alice  "),
            (KEY_LAN_PASSWORD, "s3cret"),
        ]);

        assert_eq!(settings.log_level, "debug");
        assert_eq!(settings.domain_strategy, "AsIs");
        assert!(!settings.bypass_cn);
        assert!(!settings.bypass_private);
        assert!(settings.block_ads);
        assert!(settings.block_quic);
        assert_eq!(settings.bypass_list, "example.com\n10.0.0.0/8");
        assert_eq!(settings.outbound_rules, "example.com block");
        assert!(!settings.sniffing_enabled);
        assert!(!settings.sniff_http);
        assert!(settings.sniff_tls);
        assert!(!settings.sniff_quic);
        assert!(settings.sniff_route_only);
        assert!(settings.fragment_enabled);
        assert_eq!(settings.fragment_packets, "1-3");
        assert_eq!(settings.fragment_length, "64-128");
        assert_eq!(settings.fragment_interval, "5");
        assert!(settings.mux_enabled);
        assert_eq!(settings.mux_concurrency, 16);
        assert!(!settings.ipv6_enabled);
        assert_eq!(settings.local_dns, "223.5.5.5");
        assert_eq!(settings.remote_dns, "https://1.1.1.1/dns-query");
        assert!(settings.fake_dns_enabled);
        assert_eq!(settings.fake_dns_ip_pool, "198.18.0.0/16");
        assert_eq!(settings.fake_dns_pool_size, 32768);
        assert!(settings.tun_enabled);
        assert_eq!(settings.tun_name, "cloak9");
        assert_eq!(settings.tun_mtu, 1420);
        assert_eq!(settings.tun_gateway, "10.10.0.1/16");
        assert!(!settings.tun_auto_route);
        assert!(!settings.tun_strict_route);
        assert_eq!(settings.tun_stack, "gvisor");
        assert!(settings.lan_enabled);
        assert_eq!(settings.lan_username, "alice");
        assert_eq!(settings.lan_password, "s3cret");
        assert_eq!(settings.lan_account(), Some(("alice", "s3cret")));
    }

    #[test]
    fn mux_concurrency_and_tun_stack_survive_a_database_round_trip() {
        let database = Database::in_memory().unwrap();
        let settings = XraySettings {
            mux_enabled: true,
            mux_concurrency: 16,
            mux_xudp_concurrency: 32,
            mux_proxy_udp443: "allow".to_string(),
            local_socks_port: 1080,
            local_http_port: 1081,
            tun_enabled: true,
            tun_stack: "gvisor".to_string(),
            ..XraySettings::default()
        };

        settings.save(&database).unwrap();

        let reloaded = XraySettings::load(&database);
        assert_eq!(reloaded, settings);
        assert_eq!(reloaded.mux_concurrency, 16);
        assert_eq!(reloaded.mux_xudp_concurrency, 32);
        assert_eq!(reloaded.mux_proxy_udp443, "allow");
        assert_eq!(reloaded.local_socks_port, 1080);
        assert_eq!(reloaded.local_http_port, 1081);
        assert_eq!(reloaded.tun_stack, "gvisor");
    }

    #[test]
    fn changing_a_setting_requires_a_core_restart() {
        let current = XraySettings::default();
        let changed = XraySettings {
            log_level: "debug".to_string(),
            ..current.clone()
        };
        assert!(current.requires_core_restart(&changed));
        assert!(!current.requires_core_restart(&current.clone()));
        // Unlock recovery is app-side behavior, not part of the core config.
        let unlocked = XraySettings {
            restart_on_unlock: !current.restart_on_unlock,
            ..current.clone()
        };
        assert!(!current.requires_core_restart(&unlocked));
    }

    #[test]
    fn local_ports_must_be_valid_and_distinct() {
        let same_port = XraySettings {
            local_socks_port: 1080,
            local_http_port: 1080,
            ..XraySettings::default()
        };
        assert!(same_port.validate().is_err());

        let zero_port = XraySettings {
            local_socks_port: 0,
            ..XraySettings::default()
        };
        assert!(zero_port.validate().is_err());

        let unknown_udp_policy = XraySettings {
            mux_proxy_udp443: "drop".to_string(),
            ..XraySettings::default()
        };
        assert!(unknown_udp_policy.validate().is_err());

        let too_much_xudp = XraySettings {
            mux_xudp_concurrency: 1025,
            ..XraySettings::default()
        };
        assert!(too_much_xudp.validate().is_err());
    }

    #[test]
    fn a_half_filled_lan_credential_pair_means_no_authentication() {
        let settings = XraySettings {
            lan_username: "alice".to_string(),
            ..XraySettings::default()
        };
        assert_eq!(settings.lan_account(), None);

        let settings = XraySettings {
            lan_password: "secret".to_string(),
            ..XraySettings::default()
        };
        assert_eq!(settings.lan_account(), None);
    }

    #[test]
    fn corrupt_values_fall_back_to_defaults() {
        let settings = load_from(&[
            (KEY_LOG_LEVEL, "verbose"),
            (KEY_DOMAIN_STRATEGY, "Always"),
            (KEY_BYPASS_CN, "maybe"),
            (KEY_MUX_CONCURRENCY, "0"),
            (KEY_FAKE_DNS_POOL, "not-a-cidr"),
            (KEY_FAKE_DNS_POOL_SIZE, "0"),
            (KEY_TUN_MTU, "10"),
            (KEY_TUN_GATEWAY, "10.0.0.1"),
            (KEY_TUN_STACK, "kernel"),
            (KEY_FRAGMENT_PACKETS, "abc"),
            (KEY_FRAGMENT_LENGTH, "0-10"),
            (KEY_FRAGMENT_INTERVAL, "x"),
        ]);

        assert_eq!(settings, XraySettings::default());
    }

    #[test]
    fn validation_rejects_invalid_tun_and_fake_dns_values() {
        let mut settings = XraySettings::default();
        assert!(settings.validate().is_ok());

        settings.fake_dns_enabled = true;
        settings.fake_dns_ip_pool = "10.0.0.1".to_string();
        assert!(settings.validate().is_err());

        settings.fake_dns_ip_pool = "198.18.0.0/15".to_string();
        // A /24 has 256 addresses; the default 65535 must be rejected instead
        // of making Xray fail at startup.
        settings.fake_dns_ip_pool = "198.18.0.0/24".to_string();
        assert!(settings.validate().is_err());
        settings.fake_dns_pool_size = 200;
        assert!(settings.validate().is_ok());
        settings.fake_dns_ip_pool = "198.18.0.0/15".to_string();
        settings.tun_enabled = true;
        settings.tun_gateway = "fc00::1/64".to_string();
        assert!(settings.validate().is_err());

        settings.tun_gateway = "10.0.0.1/16".to_string();
        settings.tun_mtu = 100;
        assert!(settings.validate().is_err());

        settings.tun_mtu = 1500;
        settings.tun_stack = "kernel".to_string();
        assert!(settings.validate().is_err());

        settings.tun_stack = "system".to_string();
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn empty_local_dns_is_valid() {
        let settings = XraySettings::default();
        assert!(settings.validate().is_ok());

        let settings = XraySettings {
            local_dns: " 223.5.5.5 ".to_string(),
            ..XraySettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn bypass_entries_are_split_into_domains_and_ips() {
        let entries = bypass_entries(
            "example.com\n*.example.org\nfull:example.net\ngeosite:apple\n10.0.0.0/8\n2001:db8::/32\n1.1.1.1\ngeoip:cn\n# ignored\n\n",
        );

        assert_eq!(
            entries.domains,
            vec![
                "domain:example.com",
                "domain:example.org",
                "full:example.net",
                "geosite:apple"
            ]
        );
        assert_eq!(
            entries.ips,
            vec!["10.0.0.0/8", "2001:db8::/32", "1.1.1.1", "geoip:cn"]
        );
    }

    #[test]
    fn invalid_bypass_entries_are_rejected() {
        assert!(validate_bypass_list("example.com\n# comment\n10.0.0.0/8").is_ok());
        assert!(validate_bypass_list("10.0.0.0/33").is_err());
        assert!(validate_bypass_list("not a domain").is_err());
        assert!(validate_bypass_list("domain:").is_err());

        let settings = XraySettings {
            bypass_list: "example.com\n10.0.0.0/33".to_string(),
            ..XraySettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn outbound_rules_are_split_into_matchers_and_targets() {
        let rules = outbound_rules(
            "example.com proxy\n*.example.org direct\nfull:example.net block\n10.0.0.0/8 direct\ngeoip:cn block\n# ignored\n",
        );

        assert_eq!(
            rules,
            vec![
                OutboundRule {
                    matcher: RuleMatcher::Domain("domain:example.com".to_string()),
                    target: OutboundTarget::Proxy,
                },
                OutboundRule {
                    matcher: RuleMatcher::Domain("domain:example.org".to_string()),
                    target: OutboundTarget::Direct,
                },
                OutboundRule {
                    matcher: RuleMatcher::Domain("full:example.net".to_string()),
                    target: OutboundTarget::Block,
                },
                OutboundRule {
                    matcher: RuleMatcher::Ip("10.0.0.0/8".to_string()),
                    target: OutboundTarget::Direct,
                },
                OutboundRule {
                    matcher: RuleMatcher::Ip("geoip:cn".to_string()),
                    target: OutboundTarget::Block,
                },
            ]
        );
    }

    #[test]
    fn invalid_outbound_rules_are_rejected() {
        assert!(validate_outbound_rules("example.com proxy\n10.0.0.0/8 direct").is_ok());
        assert!(validate_outbound_rules("example.com").is_err());
        assert!(validate_outbound_rules("example.com tunnel").is_err());
        assert!(validate_outbound_rules("10.0.0.0/33 block").is_err());
        assert!(validate_outbound_rules("example.com direct extra").is_err());

        let settings = XraySettings {
            outbound_rules: "example.com tunnel".to_string(),
            ..XraySettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn fragment_values_follow_xray_ranges() {
        let mut settings = XraySettings::default();
        assert!(settings.validate().is_ok());

        settings.fragment_enabled = true;
        assert!(settings.validate().is_ok());

        settings.fragment_packets = "0".to_string();
        assert!(settings.validate().is_err());

        settings.fragment_packets = "tlshello".to_string();
        settings.fragment_length = "200-100".to_string();
        assert!(settings.validate().is_err());

        settings.fragment_length = "100-200".to_string();
        settings.fragment_interval = "0".to_string();
        assert!(settings.validate().is_ok());

        settings.fragment_interval = "10-x".to_string();
        assert!(settings.validate().is_err());
    }

    #[test]
    fn dns_servers_accept_the_forms_xray_supports() {
        for value in [
            "1.1.1.1",
            "1.1.1.1:53",
            "https://1.1.1.1/dns-query",
            "https+local://dns.google/dns-query",
            "tls://dns.google:853",
            "tcp://8.8.8.8",
            "2001:4860:4860::8888",
            "[2001:4860:4860::8888]:53",
        ] {
            let settings = XraySettings {
                remote_dns: value.to_string(),
                ..XraySettings::default()
            };
            assert!(settings.validate().is_ok(), "{value} should be accepted");
        }

        for value in ["ftp://1.1.1.1", "1.1.1.1 8.8.8.8", "1.1.1.1:not-a-port"] {
            let settings = XraySettings {
                remote_dns: value.to_string(),
                ..XraySettings::default()
            };
            assert!(settings.validate().is_err(), "{value} should be rejected");
        }
    }

    #[test]
    fn expanded_rule_matchers_are_parsed() {
        let rules = outbound_rules(
            "process:firefox direct\n\
             port:443 proxy\n\
             sourcePort:1000-2000 direct\n\
             localPort:1080 proxy\n\
             network:udp block\n\
             sourceIP:10.0.0.0/8 direct\n\
             localIP:192.168.1.0/24 proxy\n\
             inboundTag:cloak-socks-in direct\n\
             protocol:tls,http proxy\n\
             user:alice@example.com block\n\
             vlessRoute:1-3 direct",
        );

        assert_eq!(
            rules[0].matcher,
            RuleMatcher::Process("firefox".to_string())
        );
        assert_eq!(rules[1].matcher, RuleMatcher::Port("443".to_string()));
        assert_eq!(
            rules[2].matcher,
            RuleMatcher::SourcePort("1000-2000".to_string())
        );
        assert_eq!(rules[3].matcher, RuleMatcher::LocalPort("1080".to_string()));
        assert_eq!(rules[4].matcher, RuleMatcher::Network("udp".to_string()));
        assert_eq!(
            rules[5].matcher,
            RuleMatcher::SourceIp("10.0.0.0/8".to_string())
        );
        assert_eq!(
            rules[6].matcher,
            RuleMatcher::LocalIp("192.168.1.0/24".to_string())
        );
        assert_eq!(
            rules[7].matcher,
            RuleMatcher::InboundTag("cloak-socks-in".to_string())
        );
        assert_eq!(
            rules[8].matcher,
            RuleMatcher::Protocol("tls,http".to_string())
        );
        assert_eq!(
            rules[9].matcher,
            RuleMatcher::User("alice@example.com".to_string())
        );
        assert_eq!(
            rules[10].matcher,
            RuleMatcher::VlessRoute("1-3".to_string())
        );
        assert_eq!(rules[10].target, OutboundTarget::Direct);

        assert!(validate_outbound_rules("network:icmp direct").is_err());
        assert!(validate_outbound_rules("port:not-a-port direct").is_err());
        assert!(validate_outbound_rules("protocol:ftp proxy").is_err());
    }

    #[test]
    fn new_dialer_and_dns_values_round_trip() {
        let database = Database::in_memory().unwrap();
        let settings = XraySettings {
            dns_use_system_hosts: true,
            sockopt_tcp_fast_open: true,
            sockopt_tcpcongestion: "bbr".to_string(),
            dynamic_local_ports: true,
            restart_on_unlock: true,
            ..XraySettings::default()
        };

        settings.save(&database).unwrap();
        let reloaded = XraySettings::load(&database);
        assert_eq!(reloaded, settings);
        assert!(reloaded.dynamic_local_ports);
    }

    #[test]
    fn invalid_new_settings_are_rejected() {
        let settings = XraySettings {
            sockopt_tcpcongestion: "westwood".to_string(),
            ..XraySettings::default()
        };
        assert!(settings.validate().is_err());
    }
}
