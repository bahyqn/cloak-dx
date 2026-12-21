use super::{database::Database, proxy_core::ProxyCoreService};

pub const LOG_LEVELS: &[&str] = &["silent", "error", "warning", "info", "debug"];
pub const DEFAULT_LOG_LEVEL: &str = "info";

pub const ROUTING_MODES: &[&str] = &["rule", "global", "direct"];
pub const DEFAULT_ROUTING_MODE: &str = "rule";

pub const TUN_STACKS: &[&str] = &["system", "gvisor", "mixed"];
pub const DEFAULT_TUN_STACK: &str = "mixed";

pub const DEFAULT_MIXED_PORT: u16 = 2080;
pub const DEFAULT_LAN_PORT: u16 = 2090;
pub const DEFAULT_TUN_NAME: &str = "cloak0";
pub const DEFAULT_TUN_MTU: u32 = 1500;
pub const TUN_MTU_OPTIONS: &[u32] = &[1280, 1380, 1420, 1500, 9000];
pub const DEFAULT_FAKE_DNS_IPV4_POOL: &str = "198.18.0.0/15";
pub const DEFAULT_FAKE_DNS_IPV6_POOL: &str = "fc00::/18";

const KEY_LOG_LEVEL: &str = "mihomo_log_level";
const KEY_IPV6_ENABLED: &str = "mihomo_ipv6_enabled";
const KEY_MIXED_PORT: &str = "mihomo_mixed_port";
const KEY_DYNAMIC_LOCAL_PORTS: &str = "mihomo_dynamic_local_ports";
const KEY_LAN_ENABLED: &str = "mihomo_lan_enabled";
const KEY_LAN_PORT: &str = "mihomo_lan_port";
const KEY_ROUTING_MODE: &str = "mihomo_routing_mode";
const KEY_BYPASS_CN: &str = "mihomo_bypass_cn";
const KEY_BYPASS_PRIVATE: &str = "mihomo_bypass_private";
const KEY_BLOCK_ADS: &str = "mihomo_block_ads";
const KEY_BLOCK_QUIC: &str = "mihomo_block_quic";
const KEY_CUSTOM_RULES: &str = "mihomo_custom_rules";
const KEY_LOCAL_DNS: &str = "mihomo_local_dns";
const KEY_REMOTE_DNS: &str = "mihomo_remote_dns";
const KEY_FAKE_DNS_ENABLED: &str = "mihomo_fake_dns_enabled";
const KEY_FAKE_DNS_IPV4_POOL: &str = "mihomo_fake_dns_ipv4_pool";
const KEY_FAKE_DNS_IPV6_POOL: &str = "mihomo_fake_dns_ipv6_pool";
const KEY_TUN_ENABLED: &str = "mihomo_tun_enabled";
const KEY_TUN_NAME: &str = "mihomo_tun_name";
const KEY_TUN_MTU: &str = "mihomo_tun_mtu";
const KEY_TUN_STACK: &str = "mihomo_tun_stack";
const KEY_TUN_AUTO_ROUTE: &str = "mihomo_tun_auto_route";
const KEY_TUN_AUTO_DETECT_INTERFACE: &str = "mihomo_tun_auto_detect_interface";
const KEY_TUN_STRICT_ROUTE: &str = "mihomo_tun_strict_route";
const KEY_SNIFFING_ENABLED: &str = "mihomo_sniffing_enabled";
const KEY_STORE_SELECTED: &str = "mihomo_store_selected";

/// mihomo options that feed the Clash YAML config the app generates for it.
///
/// The values are stored under their own `mihomo_*` keys, so changing a
/// sing-box or Xray field can never alter mihomo behavior and vice versa.
/// Saving them restarts a running mihomo core; when another engine is running
/// (or nothing is), they apply the next time mihomo starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MihomoSettings {
    pub log_level: String,
    pub ipv6_enabled: bool,
    /// Loopback mixed inbound port, also used by the system proxy.
    pub mixed_port: u16,
    /// Pick a fresh random free mixed port on every core start.
    pub dynamic_local_ports: bool,
    pub lan_enabled: bool,
    /// Mixed inbound port exposed to the local network.
    pub lan_port: u16,
    pub routing_mode: String,
    pub bypass_cn: bool,
    pub bypass_private: bool,
    pub block_ads: bool,
    pub block_quic: bool,
    /// Extra `<domain-or-ip> <direct|proxy|block>` rules.
    pub custom_rules: String,
    /// Resolver for direct traffic. Empty uses the system resolver.
    pub local_dns: String,
    /// Resolver for proxied traffic. Empty uses the system resolver.
    pub remote_dns: String,
    pub fake_dns_enabled: bool,
    pub fake_dns_ipv4_pool: String,
    pub fake_dns_ipv6_pool: String,
    pub tun_enabled: bool,
    pub tun_name: String,
    pub tun_mtu: u32,
    pub tun_stack: String,
    pub tun_auto_route: bool,
    pub tun_auto_detect_interface: bool,
    pub tun_strict_route: bool,
    pub sniffing_enabled: bool,
    /// Persist the selected node across restarts.
    pub store_selected: bool,
}

impl Default for MihomoSettings {
    fn default() -> Self {
        Self {
            log_level: DEFAULT_LOG_LEVEL.to_string(),
            ipv6_enabled: true,
            mixed_port: DEFAULT_MIXED_PORT,
            dynamic_local_ports: false,
            lan_enabled: false,
            lan_port: DEFAULT_LAN_PORT,
            routing_mode: DEFAULT_ROUTING_MODE.to_string(),
            bypass_cn: true,
            bypass_private: true,
            block_ads: false,
            block_quic: false,
            custom_rules: String::new(),
            local_dns: String::new(),
            remote_dns: String::new(),
            fake_dns_enabled: false,
            fake_dns_ipv4_pool: DEFAULT_FAKE_DNS_IPV4_POOL.to_string(),
            fake_dns_ipv6_pool: DEFAULT_FAKE_DNS_IPV6_POOL.to_string(),
            tun_enabled: false,
            tun_name: DEFAULT_TUN_NAME.to_string(),
            tun_mtu: DEFAULT_TUN_MTU,
            tun_stack: DEFAULT_TUN_STACK.to_string(),
            tun_auto_route: true,
            tun_auto_detect_interface: true,
            tun_strict_route: false,
            sniffing_enabled: true,
            store_selected: false,
        }
    }
}

impl MihomoSettings {
    pub fn load(database: &Database) -> Self {
        Self::from_values(|key| database.get_setting(key).ok().flatten())
    }

    /// Rejects values that would make mihomo refuse to start.
    pub fn validate(&self) -> Result<(), String> {
        if !LOG_LEVELS.contains(&self.log_level.as_str()) {
            return Err(format!("Unknown mihomo log level: {}", self.log_level));
        }
        if self.mixed_port == 0 {
            return Err("The mixed port must be between 1 and 65535.".to_string());
        }
        if self.lan_port == 0 {
            return Err("The LAN port must be between 1 and 65535.".to_string());
        }
        if self.lan_enabled && self.lan_port == self.mixed_port {
            return Err("The LAN port must differ from the mixed port.".to_string());
        }
        if !ROUTING_MODES.contains(&self.routing_mode.as_str()) {
            return Err(format!(
                "Unknown mihomo routing mode: {}",
                self.routing_mode
            ));
        }
        validate_custom_rules(&self.custom_rules)?;
        if !self.local_dns.trim().is_empty() && !looks_like_dns_server(self.local_dns.trim()) {
            return Err("Local DNS must be an IP address, IP:port, or a DNS URL.".to_string());
        }
        if !self.remote_dns.trim().is_empty() && !looks_like_dns_server(self.remote_dns.trim()) {
            return Err("Remote DNS must be an IP address, IP:port, or a DNS URL.".to_string());
        }
        if self.fake_dns_enabled {
            if !is_cidr(&self.fake_dns_ipv4_pool, IpVersion::V4) {
                return Err(
                    "The FakeDNS IPv4 range must be a CIDR such as 198.18.0.0/15.".to_string(),
                );
            }
            if !self.fake_dns_ipv6_pool.trim().is_empty()
                && !is_cidr(&self.fake_dns_ipv6_pool, IpVersion::V6)
            {
                return Err("The FakeDNS IPv6 range must be a CIDR such as fc00::/18.".to_string());
            }
        }
        if self.tun_enabled {
            let name = self.tun_name.trim();
            if name.is_empty()
                || name.len() > 15
                || !name.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
                })
            {
                return Err(
                    "The TUN interface name must be 1-15 characters using only letters, digits, `_`, `-` or `.`."
                        .to_string(),
                );
            }
            if !(576..=9000).contains(&self.tun_mtu) {
                return Err("The TUN MTU must be between 576 and 9000.".to_string());
            }
            if !TUN_STACKS.contains(&self.tun_stack.as_str()) {
                return Err(format!("Unknown TUN stack: {}", self.tun_stack));
            }
        }
        Ok(())
    }

    /// Persists every option so the UI and a future generated config never
    /// disagree about a partially saved state.
    pub fn save(&self, database: &Database) -> Result<(), String> {
        self.validate()?;

        let entries: [(&str, String); 26] = [
            (KEY_LOG_LEVEL, self.log_level.clone()),
            (KEY_IPV6_ENABLED, bool_value(self.ipv6_enabled)),
            (KEY_MIXED_PORT, self.mixed_port.to_string()),
            (
                KEY_DYNAMIC_LOCAL_PORTS,
                bool_value(self.dynamic_local_ports),
            ),
            (KEY_LAN_ENABLED, bool_value(self.lan_enabled)),
            (KEY_LAN_PORT, self.lan_port.to_string()),
            (KEY_ROUTING_MODE, self.routing_mode.clone()),
            (KEY_BYPASS_CN, bool_value(self.bypass_cn)),
            (KEY_BYPASS_PRIVATE, bool_value(self.bypass_private)),
            (KEY_BLOCK_ADS, bool_value(self.block_ads)),
            (KEY_BLOCK_QUIC, bool_value(self.block_quic)),
            (KEY_CUSTOM_RULES, self.custom_rules.clone()),
            (KEY_LOCAL_DNS, self.local_dns.clone()),
            (KEY_REMOTE_DNS, self.remote_dns.clone()),
            (KEY_FAKE_DNS_ENABLED, bool_value(self.fake_dns_enabled)),
            (KEY_FAKE_DNS_IPV4_POOL, self.fake_dns_ipv4_pool.clone()),
            (KEY_FAKE_DNS_IPV6_POOL, self.fake_dns_ipv6_pool.clone()),
            (KEY_TUN_ENABLED, bool_value(self.tun_enabled)),
            (KEY_TUN_NAME, self.tun_name.clone()),
            (KEY_TUN_MTU, self.tun_mtu.to_string()),
            (KEY_TUN_STACK, self.tun_stack.clone()),
            (KEY_TUN_AUTO_ROUTE, bool_value(self.tun_auto_route)),
            (
                KEY_TUN_AUTO_DETECT_INTERFACE,
                bool_value(self.tun_auto_detect_interface),
            ),
            (KEY_TUN_STRICT_ROUTE, bool_value(self.tun_strict_route)),
            (KEY_SNIFFING_ENABLED, bool_value(self.sniffing_enabled)),
            (KEY_STORE_SELECTED, bool_value(self.store_selected)),
        ];

        for (key, value) in entries {
            database
                .set_setting(key, &value)
                .map_err(|error| format!("Could not save mihomo settings: {error}"))?;
        }
        Ok(())
    }

    fn from_values(mut lookup: impl FnMut(&str) -> Option<String>) -> Self {
        let defaults = Self::default();

        let log_level = lookup(KEY_LOG_LEVEL)
            .filter(|value| is_known(value, LOG_LEVELS))
            .unwrap_or(defaults.log_level);
        let ipv6_enabled = parse_bool(lookup(KEY_IPV6_ENABLED), defaults.ipv6_enabled);
        let mixed_port = parse_port(lookup(KEY_MIXED_PORT), defaults.mixed_port);
        let dynamic_local_ports = parse_bool(
            lookup(KEY_DYNAMIC_LOCAL_PORTS),
            defaults.dynamic_local_ports,
        );
        let lan_enabled = parse_bool(lookup(KEY_LAN_ENABLED), defaults.lan_enabled);
        let lan_port = match parse_port(lookup(KEY_LAN_PORT), defaults.lan_port) {
            port if port != mixed_port => port,
            _ if defaults.lan_port != mixed_port => defaults.lan_port,
            _ if mixed_port < u16::MAX => mixed_port + 1,
            _ => mixed_port - 1,
        };
        let routing_mode = lookup(KEY_ROUTING_MODE)
            .filter(|value| is_known(value, ROUTING_MODES))
            .unwrap_or(defaults.routing_mode);
        let bypass_cn = parse_bool(lookup(KEY_BYPASS_CN), defaults.bypass_cn);
        let bypass_private = parse_bool(lookup(KEY_BYPASS_PRIVATE), defaults.bypass_private);
        let block_ads = parse_bool(lookup(KEY_BLOCK_ADS), defaults.block_ads);
        let block_quic = parse_bool(lookup(KEY_BLOCK_QUIC), defaults.block_quic);
        let custom_rules = lookup(KEY_CUSTOM_RULES).unwrap_or_default();
        let local_dns = lookup(KEY_LOCAL_DNS)
            .map(|value| value.trim().to_string())
            .filter(|value| value.is_empty() || looks_like_dns_server(value))
            .unwrap_or_default();
        let remote_dns = lookup(KEY_REMOTE_DNS)
            .map(|value| value.trim().to_string())
            .filter(|value| value.is_empty() || looks_like_dns_server(value))
            .unwrap_or_default();
        let fake_dns_enabled = parse_bool(lookup(KEY_FAKE_DNS_ENABLED), defaults.fake_dns_enabled);
        let fake_dns_ipv4_pool = lookup(KEY_FAKE_DNS_IPV4_POOL)
            .filter(|value| is_cidr(value, IpVersion::V4))
            .unwrap_or(defaults.fake_dns_ipv4_pool);
        let fake_dns_ipv6_pool = lookup(KEY_FAKE_DNS_IPV6_POOL)
            .filter(|value| value.trim().is_empty() || is_cidr(value, IpVersion::V6))
            .unwrap_or(defaults.fake_dns_ipv6_pool);
        let tun_enabled = parse_bool(lookup(KEY_TUN_ENABLED), defaults.tun_enabled);
        let tun_name = lookup(KEY_TUN_NAME)
            .map(|value| value.trim().to_string())
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 15
                    && value.chars().all(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
                    })
            })
            .unwrap_or(defaults.tun_name);
        let tun_mtu = lookup(KEY_TUN_MTU)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|value| (576..=9000).contains(value))
            .unwrap_or(defaults.tun_mtu);
        let tun_stack = lookup(KEY_TUN_STACK)
            .filter(|value| is_known(value, TUN_STACKS))
            .unwrap_or(defaults.tun_stack);
        let tun_auto_route = parse_bool(lookup(KEY_TUN_AUTO_ROUTE), defaults.tun_auto_route);
        let tun_auto_detect_interface = parse_bool(
            lookup(KEY_TUN_AUTO_DETECT_INTERFACE),
            defaults.tun_auto_detect_interface,
        );
        let tun_strict_route = parse_bool(lookup(KEY_TUN_STRICT_ROUTE), defaults.tun_strict_route);
        let sniffing_enabled = parse_bool(lookup(KEY_SNIFFING_ENABLED), defaults.sniffing_enabled);
        let store_selected = parse_bool(lookup(KEY_STORE_SELECTED), defaults.store_selected);

        Self {
            log_level,
            ipv6_enabled,
            mixed_port,
            dynamic_local_ports,
            lan_enabled,
            lan_port,
            routing_mode,
            bypass_cn,
            bypass_private,
            block_ads,
            block_quic,
            custom_rules,
            local_dns,
            remote_dns,
            fake_dns_enabled,
            fake_dns_ipv4_pool,
            fake_dns_ipv6_pool,
            tun_enabled,
            tun_name,
            tun_mtu,
            tun_stack,
            tun_auto_route,
            tun_auto_detect_interface,
            tun_strict_route,
            sniffing_enabled,
            store_selected,
        }
    }
}

/// Saves new mihomo settings and applies them to the running core.
///
/// Mirrors `sing_box_settings::apply_settings`: a running mihomo is restarted
/// with the same subscription and node, and a failed restart restores the
/// previous values on disk.
pub fn apply_settings(
    proxy_core: &ProxyCoreService,
    database: &Database,
    previous: &MihomoSettings,
    next: &MihomoSettings,
) -> Result<String, String> {
    next.save(database)?;

    let status = proxy_core.status();
    if !status.running || status.engine.as_deref() != Some("mihomo") {
        return Ok("Saved. mihomo will use these settings when it starts.".to_string());
    }

    match proxy_core.reload_running_subscription(database) {
        Ok(Some(_)) => Ok(
            "Saved and applied. The running core was restarted with the new settings.".to_string(),
        ),
        Ok(None) => {
            Ok("Saved. No core is running; the settings apply at the next start.".to_string())
        }
        Err(error) => {
            let restored = previous
                .save(database)
                .and_then(|()| proxy_core.reload_running_subscription(database).map(|_| ()));
            Err(match restored {
                Ok(()) => format!(
                    "Could not apply the new settings: {error}. The previous settings were restored."
                ),
                Err(restore_error) => format!(
                    "Could not apply the new settings: {error}. Restoring the previous settings also failed: {restore_error}"
                ),
            })
        }
    }
}

fn is_known(value: &str, known: &[&str]) -> bool {
    known.contains(&value)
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

fn parse_port(value: Option<String>, default: u16) -> u16 {
    value
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|value| *value != 0)
        .unwrap_or(default)
}

fn validate_custom_rules(value: &str) -> Result<(), String> {
    for (index, raw) in value.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let destination = parts.next();
        let target = parts.next();
        let Some(destination) = destination else {
            return Err(format!(
                "Routing rules line {} must look like `<domain-or-ip> <direct|proxy|block>`: {line}",
                index + 1
            ));
        };
        if !is_rule_destination(destination) {
            return Err(format!(
                "Routing rules line {} has an invalid domain or IP address: {line}",
                index + 1
            ));
        }
        if !matches!(target, Some("direct" | "proxy" | "block")) {
            return Err(format!(
                "Routing rules line {} must look like `<domain-or-ip> <direct|proxy|block>`: {line}",
                index + 1
            ));
        }
        if parts.next().is_some() {
            return Err(format!(
                "Routing rules line {} must look like `<domain-or-ip> <direct|proxy|block>`: {line}",
                index + 1
            ));
        }
    }
    Ok(())
}

fn is_rule_destination(value: &str) -> bool {
    if value.contains('/') {
        is_cidr(value, IpVersion::V4) || is_cidr(value, IpVersion::V6)
    } else {
        value.parse::<std::net::IpAddr>().is_ok() || is_domain_name(value)
    }
}

#[derive(Clone, Copy)]
enum IpVersion {
    V4,
    V6,
}

fn is_cidr(value: &str, version: IpVersion) -> bool {
    let Some((address, prefix)) = value.split_once('/') else {
        return false;
    };
    let prefix = prefix.parse::<u8>().ok();
    match version {
        IpVersion::V4 => {
            address.parse::<std::net::Ipv4Addr>().is_ok()
                && prefix.is_some_and(|prefix| prefix <= 32)
        }
        IpVersion::V6 => {
            address.parse::<std::net::Ipv6Addr>().is_ok()
                && prefix.is_some_and(|prefix| prefix <= 128)
        }
    }
}

/// Accepts `1.1.1.1`, `1.1.1.1:53`, `https://1.1.1.1/dns-query`, and plain
/// hostnames such as `dns.google:853`.
fn looks_like_dns_server(value: &str) -> bool {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return false;
    }
    let address = match value.split_once("://") {
        Some((scheme, rest)) => {
            if !matches!(
                scheme.to_ascii_lowercase().as_str(),
                "tcp" | "udp" | "tls" | "quic" | "https"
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
    if authority.parse::<std::net::IpAddr>().is_ok() {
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

fn is_domain_name(value: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_documented_mihomo_values() {
        let settings = MihomoSettings::default();
        assert_eq!(settings.log_level, "info");
        assert_eq!(settings.mixed_port, DEFAULT_MIXED_PORT);
        assert_eq!(settings.routing_mode, "rule");
        assert_eq!(settings.tun_stack, "mixed");
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn all_values_survive_a_database_round_trip() {
        let database = Database::in_memory().unwrap();
        let settings = MihomoSettings {
            log_level: "debug".to_string(),
            ipv6_enabled: false,
            mixed_port: 3080,
            dynamic_local_ports: true,
            lan_enabled: true,
            lan_port: 3090,
            routing_mode: "global".to_string(),
            bypass_cn: false,
            bypass_private: false,
            block_ads: true,
            block_quic: true,
            custom_rules: "example.com direct\n10.0.0.0/8 block".to_string(),
            local_dns: "1.1.1.1".to_string(),
            remote_dns: "https://8.8.8.8/dns-query".to_string(),
            fake_dns_enabled: true,
            fake_dns_ipv4_pool: "198.19.0.0/16".to_string(),
            fake_dns_ipv6_pool: "fd00::/48".to_string(),
            tun_enabled: true,
            tun_name: "mihomo0".to_string(),
            tun_mtu: 1420,
            tun_stack: "gvisor".to_string(),
            tun_auto_route: false,
            tun_auto_detect_interface: false,
            tun_strict_route: true,
            sniffing_enabled: false,
            store_selected: true,
        };
        settings.save(&database).unwrap();

        assert_eq!(MihomoSettings::load(&database), settings);
    }

    #[test]
    fn corrupt_values_fall_back_to_defaults() {
        let database = Database::in_memory().unwrap();
        for (key, value) in [
            (KEY_LOG_LEVEL, "verbose"),
            (KEY_MIXED_PORT, "0"),
            (KEY_LAN_PORT, "2080"),
            (KEY_ROUTING_MODE, "sometimes"),
            (KEY_LOCAL_DNS, "not a dns server"),
            (KEY_FAKE_DNS_IPV4_POOL, "not-a-cidr"),
            (KEY_TUN_MTU, "99999"),
            (KEY_TUN_STACK, "magic"),
        ] {
            database.set_setting(key, value).unwrap();
        }

        let settings = MihomoSettings::load(&database);
        let defaults = MihomoSettings::default();
        assert_eq!(settings.log_level, defaults.log_level);
        assert_eq!(settings.mixed_port, defaults.mixed_port);
        assert_eq!(settings.lan_port, defaults.lan_port);
        assert_eq!(settings.routing_mode, defaults.routing_mode);
        assert_eq!(settings.local_dns, defaults.local_dns);
        assert_eq!(settings.fake_dns_ipv4_pool, defaults.fake_dns_ipv4_pool);
        assert_eq!(settings.tun_mtu, defaults.tun_mtu);
        assert_eq!(settings.tun_stack, defaults.tun_stack);
    }

    #[test]
    fn validation_rejects_values_mihomo_cannot_use() {
        let settings = MihomoSettings {
            mixed_port: 0,
            ..MihomoSettings::default()
        };
        assert!(settings.validate().is_err());

        let settings = MihomoSettings {
            custom_rules: "example.com sideways".to_string(),
            ..MihomoSettings::default()
        };
        assert!(settings.validate().is_err());

        let settings = MihomoSettings {
            tun_enabled: true,
            tun_name: "abcdefghijklmnop".to_string(),
            ..MihomoSettings::default()
        };
        assert!(settings.validate().is_err());

        let settings = MihomoSettings {
            fake_dns_enabled: true,
            fake_dns_ipv6_pool: "198.18.0.0/15".to_string(),
            ..MihomoSettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn saved_settings_do_not_touch_sing_box_keys() {
        use crate::services::sing_box_settings::SingBoxSettings;

        let database = Database::in_memory().unwrap();
        let mut sing_box = SingBoxSettings::load(&database);
        sing_box.log_level = "debug".to_string();
        sing_box.mixed_port = 3080;
        sing_box.save(&database).unwrap();

        let mihomo = MihomoSettings {
            log_level: "debug".to_string(),
            mixed_port: 4080,
            ..MihomoSettings::default()
        };
        mihomo.save(&database).unwrap();

        assert_eq!(MihomoSettings::load(&database), mihomo);
        assert_eq!(SingBoxSettings::load(&database), sing_box);
    }
}
