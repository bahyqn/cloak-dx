use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

use super::{
    database::{data_directory, Database, Subscription},
    geo_assets::geo_asset_directory,
    mihomo_config::{self, HotSwitch as MihomoHotSwitch, PreparedConfig as MihomoPreparedConfig},
    mihomo_settings::MihomoSettings,
    sing_box_config::{
        self, HotSwitch as SingBoxHotSwitch, PreparedConfig as SingBoxPreparedConfig,
    },
    sing_box_settings::SingBoxSettings,
    subscription_manager::{
        filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key,
    },
    system_proxy,
    xray_config::{
        prepare_for_test_with_interface, prepare_with_settings, HotSwitch,
        PreparedConfig as XrayPreparedConfig,
    },
    xray_settings::{XraySettings, DEFAULT_LAN_HTTP_PORT, DEFAULT_LAN_SOCKS_PORT},
};

pub const DEFAULT_SOCKS_PORT: u16 = 2080;
pub const DEFAULT_HTTP_PORT: u16 = 2081;

const LAST_DYNAMIC_SOCKS_PORT_KEY: &str = "xray_dynamic_last_socks_port";
const LAST_DYNAMIC_HTTP_PORT_KEY: &str = "xray_dynamic_last_http_port";
const LAST_DYNAMIC_MIXED_PORT_KEY: &str = "sing_box_dynamic_last_mixed_port";
const LAST_DYNAMIC_MIHOMO_MIXED_PORT_KEY: &str = "mihomo_dynamic_last_mixed_port";

const START_TIMEOUT: Duration = Duration::from_millis(300);
/// How long a core may take to open a port it is expected to listen on.
///
/// Both engines open their inbounds in a fraction of a second on an idle
/// machine, but a batch test can start dozens of cores at once, so this is
/// generous enough to survive that load without hiding a core that is
/// genuinely stuck.
const PORT_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a core gets to clean up after SIGTERM before it is killed.
///
/// With TUN enabled the core owns the interface, the routes and the nftables
/// redirect rules it created. Only a normal shutdown removes them, and closing
/// a core that is serving traffic can take a moment, so the wait is long
/// enough to let that finish; a core that is truly stuck still gets killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Test cores share one fixed config path per engine, so only one may be
/// written and started at a time; after the new core has read its config and
/// opened its port, later tests can reuse the same file safely.
static TEMP_CORE_START_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxyCoreStatus {
    pub running: bool,
    pub engine: Option<String>,
    pub pid: Option<u32>,
    pub socks_port: Option<u16>,
    pub http_port: Option<u16>,
    pub lan_socks_port: Option<u16>,
    pub lan_http_port: Option<u16>,
    pub subscription_id: Option<i64>,
    /// Key of the node the running core is actually serving.
    pub node_key: Option<String>,
    pub node_name: Option<String>,
    /// Seconds since the core started, recomputed on every status poll.
    pub uptime_seconds: Option<u64>,
    pub warning: Option<String>,
}

impl ProxyCoreStatus {
    /// Engine name used in application logs, such as `xray`.
    pub fn engine_name(&self) -> &str {
        self.engine.as_deref().unwrap_or("core")
    }
}

/// Upload and download rates measured between two statistics polls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrafficRates {
    pub uplink_bps: u64,
    pub downlink_bps: u64,
}

struct RunningCore {
    child: Child,
    config_path: PathBuf,
    executable: PathBuf,
    engine: String,
    pid: u32,
    log: CoreLog,
    socks_port: Option<u16>,
    http_port: Option<u16>,
    lan_socks_port: Option<u16>,
    lan_http_port: Option<u16>,
    api_port: Option<u16>,
    started_at: Instant,
    subscription_id: i64,
    node_key: Option<String>,
    node_name: Option<String>,
    /// Selector/balancer metadata used for live node switching.
    hot_switch: Option<LiveSwitch>,
}

/// Engine-neutral view of the mechanism that moves a running core to another
/// node. Xray uses a balancer over its API; sing-box uses a selector exposed
/// through the Clash API.
struct LiveSwitch {
    api_port: u16,
    group: String,
    selected_tag: String,
    nodes: Vec<LiveNode>,
}

struct LiveNode {
    key: String,
    name: Option<String>,
    tag: String,
}

/// Ports and config shared by both engines before starting the process.
struct PreparedRuntime {
    config: Value,
    socks_port: Option<u16>,
    http_port: Option<u16>,
    lan_socks_port: Option<u16>,
    lan_http_port: Option<u16>,
    node_name: Option<String>,
    api_port: Option<u16>,
    hot_switch: Option<LiveSwitch>,
    /// Interface and DNS address to install as the system resolver for
    /// FakeDNS. Present only for an Xray TUN config with FakeDNS and a
    /// loop-free DNS section.
    fake_dns_takeover: Option<(String, String)>,
}

/// Cumulative Xray counters and the moment they were read, used to turn the
/// next sample into a rate.
struct TrafficSample {
    uplink: u64,
    downlink: u64,
    at: Instant,
}

/// A short-lived engine process used to test a single node.
///
/// The process is cleaned up when this value is dropped. Test configs use a
/// fixed file name per engine under `runtime/` and are reused, so a test run
/// never creates a growing set of `*-test-*` files.
pub struct TemporaryCore {
    child: Child,
    socks_port: Option<u16>,
}

impl TemporaryCore {
    pub fn socks_port(&self) -> Option<u16> {
        self.socks_port
    }
}

impl Drop for TemporaryCore {
    fn drop(&mut self) {
        // Test configs never enable TUN or routing, so a hard kill cannot
        // leave routes or firewall rules behind; keeping it exit-fast also
        // keeps batch tests from waiting on a graceful shutdown per node.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Captures a core's stdout/stderr in memory for the Logs page and startup
/// error messages, without creating a log file under `runtime/`.
#[derive(Clone, Default)]
struct CoreLog {
    buffer: Arc<Mutex<Vec<u8>>>,
    readers: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
}

impl CoreLog {
    fn new() -> Self {
        Self::default()
    }

    fn attach<R: Read + Send + 'static>(&self, mut reader: R) {
        let buffer = Arc::clone(&self.buffer);
        let handle = thread::spawn(move || {
            let mut chunk = [0_u8; 4096];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => append_core_log(&buffer, &chunk[..read]),
                }
            }
        });
        self.readers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(handle);
    }

    fn join_readers(&self) {
        let handles = std::mem::take(
            &mut *self
                .readers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        for handle in handles {
            let _ = handle.join();
        }
    }

    fn page_text(&self) -> String {
        let bytes = self
            .buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let start = bytes.len().saturating_sub(CORE_LOG_PAGE_BYTES);
        let text = String::from_utf8_lossy(&bytes[start..]);
        let mut lines: Vec<&str> = text.lines().collect();
        // The first line is likely cut in half when the buffer was trimmed.
        if start > 0 && !lines.is_empty() {
            lines.remove(0);
        }
        let first = lines.len().saturating_sub(CORE_LOG_PAGE_LINES);
        lines[first..].join("\n")
    }

    fn error_tail(&self) -> String {
        let bytes = self
            .buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        trim_log_tail(&String::from_utf8_lossy(&bytes))
    }
}

const CORE_LOG_PAGE_BYTES: usize = 256 * 1024;
const CORE_LOG_PAGE_LINES: usize = 500;
const CORE_LOG_MEMORY_LIMIT: usize = 512 * 1024;

fn append_core_log(buffer: &Arc<Mutex<Vec<u8>>>, chunk: &[u8]) {
    let mut buffer = buffer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    buffer.extend_from_slice(chunk);
    if buffer.len() > CORE_LOG_MEMORY_LIMIT {
        let overflow = buffer.len() - CORE_LOG_MEMORY_LIMIT;
        buffer.drain(..overflow);
    }
}

/// Fixed file name for a temporary core's config, one per engine.
fn temporary_config_path(runtime_directory: &Path, engine: &str) -> PathBuf {
    runtime_directory.join(format!(
        "{}-test.{}",
        engine_file_stem(engine),
        config_extension(engine)
    ))
}

/// Fixed mihomo home directory reused by temporary test cores.
fn temporary_mihomo_home(runtime_directory: &Path) -> PathBuf {
    runtime_directory.join("mihomo-test-home")
}

/// Owns the running proxy core process.
///
/// Only one core can run at a time. Starting a new subscription stops the
/// previous process first, and stopping removes the generated config file.
pub struct ProxyCoreService {
    running: Mutex<Option<RunningCore>>,
    start_in_progress: AtomicBool,
    /// Incremented by every [`ProxyCoreService::stop`] while holding the
    /// `running` lock. A start captures it before spawning and refuses to
    /// install its child if a stop arrived in the meantime.
    stop_generation: AtomicU64,
    system_proxy: AtomicBool,
    system_proxy_applied: AtomicBool,
    /// Previous statistics sample, so the dashboard can show rates instead of
    /// the cumulative counters Xray exposes.
    last_traffic: Mutex<Option<TrafficSample>>,
    /// Tail of the last core started in this session, kept after it stops so
    /// the Logs page still has something to show without a log file.
    last_core_log: Mutex<Option<CoreLog>>,
}

impl Default for ProxyCoreService {
    fn default() -> Self {
        Self::new()
    }
}

impl ProxyCoreService {
    pub fn new() -> Self {
        Self {
            running: Mutex::new(None),
            start_in_progress: AtomicBool::new(false),
            stop_generation: AtomicU64::new(0),
            // Starting a core should make the network work out of the box.
            system_proxy: AtomicBool::new(true),
            system_proxy_applied: AtomicBool::new(false),
            last_traffic: Mutex::new(None),
            last_core_log: Mutex::new(None),
        }
    }

    pub fn system_proxy_enabled(&self) -> bool {
        self.system_proxy.load(Ordering::SeqCst)
    }

    /// Engine whose test data describes the current setup: the running core
    /// when one is up, otherwise the core picked in Settings.
    ///
    /// Test results are stored per engine so switching cores cannot show one
    /// engine's measurements under another. When nothing has been installed
    /// yet, Xray is the only engine a test can start.
    pub fn active_engine(&self, database: &Database) -> String {
        self.status()
            .engine
            .or_else(|| database.selected_engine().ok().flatten())
            .unwrap_or_else(|| "xray".to_string())
    }

    /// Turns the system proxy on or off. If a core is already running the
    /// system settings are updated immediately.
    pub fn set_system_proxy_enabled(&self, enabled: bool) -> Result<(), String> {
        if !enabled {
            self.system_proxy.store(false, Ordering::SeqCst);
            self.system_proxy_applied.store(false, Ordering::SeqCst);
            return system_proxy::disable();
        }

        self.system_proxy.store(true, Ordering::SeqCst);
        let status = self.status();
        if !status.running {
            return Ok(());
        }
        if let Err(error) = system_proxy::enable(
            status.http_port.unwrap_or(DEFAULT_HTTP_PORT),
            status.socks_port.unwrap_or(DEFAULT_SOCKS_PORT),
        ) {
            // The caller rolls the UI toggle back from the status; keep the
            // stored switch in sync so it never claims a proxy was applied.
            self.system_proxy.store(false, Ordering::SeqCst);
            self.system_proxy_applied.store(false, Ordering::SeqCst);
            return Err(error);
        }
        self.system_proxy_applied.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn status(&self) -> ProxyCoreStatus {
        let dead = {
            let mut running = self.lock();
            let Some(core) = running.as_mut() else {
                return ProxyCoreStatus::default();
            };

            match core.child.try_wait() {
                Ok(Some(_)) => {
                    let config_path = core.config_path.clone();
                    *running = None;
                    let _ = fs::remove_file(config_path);
                    true
                }
                Ok(None) | Err(_) => false,
            }
        };

        if dead {
            // The core went away on its own; don't leave the system pointing at
            // a port that no longer exists.
            if self.system_proxy_applied.swap(false, Ordering::SeqCst) {
                let _ = system_proxy::disable();
            }
            return ProxyCoreStatus::default();
        }

        let running = self.lock();
        running.as_ref().map(status_from).unwrap_or_default()
    }

    /// Reads Xray's cumulative inbound counters and returns the traffic rate
    /// since the previous call.
    ///
    /// The first call only records a baseline and reports zero, so the counters
    /// accumulated before the dashboard opened are not shown as one huge
    /// burst. `None` means no core with an API inbound is running (or the API
    /// call failed), which the caller renders as an idle connection.
    pub fn traffic_rates(&self) -> Option<TrafficRates> {
        let (engine, executable, api_port) = {
            let running = self.lock();
            let core = running.as_ref()?;
            (core.engine.clone(), core.executable.clone(), core.api_port?)
        };

        let (uplink, downlink) = if engine == "sing-box" || engine == "mihomo" {
            clash_connection_totals(api_port)?
        } else {
            let server = format!("127.0.0.1:{api_port}");
            let output = Command::new(&executable)
                .args(["api", "statsquery", "-s", &server])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            parse_traffic_counters(&output.stdout)?
        };

        let now = Instant::now();
        let mut last = self
            .last_traffic
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let rates = match last.as_ref() {
            Some(previous) => {
                let elapsed = now.duration_since(previous.at).as_secs_f64().max(0.001);
                TrafficRates {
                    uplink_bps: counter_rate(uplink, previous.uplink, elapsed),
                    downlink_bps: counter_rate(downlink, previous.downlink, elapsed),
                }
            }
            None => TrafficRates::default(),
        };
        *last = Some(TrafficSample {
            uplink,
            downlink,
            at: now,
        });
        Some(rates)
    }

    /// Tail of the core's own log, shown on the Logs page.
    ///
    /// Core output is captured in memory instead of a file under `runtime/`.
    /// Only the last 500 lines (and at most 256 KiB) are returned to keep a
    /// long-running core from bloating the UI.
    pub fn core_log(&self) -> Option<String> {
        if let Some(core) = self.lock().as_ref() {
            return Some(core.log.page_text());
        }
        self.last_core_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(CoreLog::page_text)
    }

    pub fn start_selected_subscription(
        &self,
        database: &Database,
    ) -> Result<ProxyCoreStatus, String> {
        let subscription = database
            .selected_subscription()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "No subscription is selected.".to_string())?;
        self.start_subscription(database, &subscription)
    }

    /// Makes a core installation the active engine.
    ///
    /// When the engine actually changes while a core is running, the node that
    /// core is serving is first stored under its own engine and the process is
    /// stopped. The next engine can then start from its own last selection, and
    /// switching back restores the node this engine was using.
    pub fn select_core(
        &self,
        database: &Database,
        engine: &str,
        channel: &str,
        version: &str,
    ) -> Result<(), String> {
        let installs = database
            .core_installs()
            .map_err(|error| error.to_string())?;
        let same_install = installs.iter().any(|install| {
            install.selected
                && install.engine == engine
                && install.channel == channel
                && install.version == version
        });
        if same_install {
            return database
                .select_core(engine, channel, version)
                .map_err(|error| error.to_string());
        }

        // Check and grant the target binary's TUN capabilities before
        // touching the running core, so a cancelled password prompt leaves
        // the previous core alone. A freshly installed build never carries
        // the capabilities its predecessor had.
        let executable = resolve_install_executable(database, engine, channel, version)?;
        ensure_tun_capabilities(&executable)?;

        let status = self.status();
        if status.running {
            if let (Some(subscription_id), Some(node_key), Some(running_engine)) = (
                status.subscription_id,
                self.running_node_key(),
                status.engine.clone(),
            ) {
                database
                    .select_subscription_node_for_engine(
                        subscription_id,
                        &running_engine,
                        &node_key,
                    )
                    .map_err(|error| error.to_string())?;
            }
            self.stop();
        }

        database
            .select_core(engine, channel, version)
            .map_err(|error| error.to_string())
    }

    fn running_node_key(&self) -> Option<String> {
        self.lock().as_ref().and_then(|core| core.node_key.clone())
    }

    pub fn start_subscription(
        &self,
        database: &Database,
        subscription: &Subscription,
    ) -> Result<ProxyCoreStatus, String> {
        let engine = database
            .selected_engine()
            .map_err(|error| error.to_string())?
            .unwrap_or_else(|| "xray".to_string());
        self.start_subscription_with_engine(database, subscription, &engine)
    }

    fn start_subscription_with_engine(
        &self,
        database: &Database,
        subscription: &Subscription,
        engine: &str,
    ) -> Result<ProxyCoreStatus, String> {
        let _start_guard = CoreStartGuard::acquire(&self.start_in_progress)?;
        // The persisted selection is shared between engines, so it can name a
        // node this engine cannot dial. Start the first node the engine does
        // support, exactly like the Proxies page displays it.
        let requested_node_key = effective_node_key(subscription, engine);
        let (prepared, executable, tun_enabled) = prepare_runtime(
            database,
            subscription,
            engine,
            requested_node_key.as_deref(),
        )?;

        // The config builders drop nodes the engine cannot load and pick the
        // first runnable one instead. Carry the node the config is really
        // pointed at into the status and the persisted selection, so the
        // Proxies page never highlights a node that is not serving traffic.
        let actual_node_key = runtime_node_key(&prepared);
        let substitution = substitution_warning(
            engine,
            requested_node_key.as_deref(),
            actual_node_key.as_deref(),
            prepared.node_name.as_deref(),
        );
        let node_key = actual_node_key.or(requested_node_key);

        // Another window — or a core left running by an app that crashed —
        // works from the same runtime directory and therefore owns the TUN
        // device, cache file and log this start would need. A second core can
        // only wait for those locks and die, and because the log is shared the
        // failure looks unrelated. Refuse the start before touching this
        // instance's core instead.
        let runtime_directory = runtime_directory()?;
        let own_pid = self.status().pid;
        if let Some((other_pid, other_engine)) = foreign_core(&runtime_directory, own_pid) {
            return Err(format!(
                "{} is already running outside this window (pid {other_pid}). Stop that proxy core or close the other cloak-dx window, then try again.",
                engine_label(&other_engine)
            ));
        }

        // TUN is unusable without file capabilities, and a freshly installed
        // or upgraded binary never carries them. Ask for them before touching
        // the running core, so a cancelled prompt leaves the old proxy alone.
        if tun_enabled {
            ensure_tun_capabilities(&executable)?;
        }

        let generation_before_stop = self.stop_generation.load(Ordering::SeqCst);
        self.stop();
        // `stop` increments the generation once while holding the lock. If the
        // counter is no longer exactly one past the pre-stop value by the time
        // this start installs its child, another stop/start raced it and the
        // start must be abandoned.
        let stop_marker = generation_before_stop.wrapping_add(1);

        let stem = engine_file_stem(engine);
        let config_path =
            runtime_directory.join(format!("{stem}-config.{}", config_extension(engine)));
        let (mut child, core_log) =
            spawn_core(engine, &executable, &prepared.config, &config_path, None)?;
        *self
            .last_core_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(core_log.clone());

        wait_until_running(engine, &mut child, &core_log, &config_path)
            .map_err(|error| tun_error_hint(engine, &executable, tun_enabled, error))?;

        let mut listening_ports = [
            prepared.socks_port,
            prepared.http_port,
            prepared.lan_socks_port,
            prepared.lan_http_port,
            prepared.api_port,
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        listening_ports.sort_unstable();
        listening_ports.dedup();
        for port in listening_ports {
            wait_for_listening(engine, &mut child, port, &core_log, &config_path)?;
        }

        // Xray's balancer has to be pointed at the selected node before any
        // system traffic is routed through the core. sing-box already starts
        // its selector with that node as the default. mihomo also lists the
        // selected node first, but `profile.store-selected` can restore a
        // previous choice from its cache database, so the selection is applied
        // through the Clash API to keep the running node equal to the one the
        // app persisted.
        if engine == "xray" {
            if let Some(hot) = prepared.hot_switch.as_ref() {
                if let Err(error) =
                    override_balancer(&executable, hot.api_port, &hot.group, &hot.selected_tag)
                {
                    terminate_core(&mut child);
                    let _ = fs::remove_file(&config_path);
                    return Err(format!(
                        "The proxy started, but the selected node could not be activated: {error}"
                    ));
                }
            }
        } else if engine == "mihomo" {
            if let Some(hot) = prepared.hot_switch.as_ref() {
                if let Err(error) = override_group(
                    engine,
                    &executable,
                    hot.api_port,
                    &hot.group,
                    &hot.selected_tag,
                ) {
                    terminate_core(&mut child);
                    let _ = fs::remove_file(&config_path);
                    return Err(format!(
                        "The proxy started, but the selected node could not be activated: {error}"
                    ));
                }
            }
        }

        let mut warning = substitution;
        // FakeDNS needs the system resolver to send its queries through the
        // TUN. Xray's own takeover blocks on systemd-resolved authorization
        // (and on the revert at shutdown), so the app sets the TUN link's
        // resolver itself. Removing the TUN device removes the setting again.
        if let Some((interface, dns)) = prepared.fake_dns_takeover.as_ref() {
            if let Err(error) = take_over_system_dns(interface, dns) {
                let dns_warning = format!(
                    "The proxy started, but FakeDNS could not take over system DNS: {error}"
                );
                warning = Some(match warning.take() {
                    Some(existing) => format!("{existing} {dns_warning}"),
                    None => dns_warning,
                });
            }
        }
        // TUN already captures every connection, so pointing the system proxy
        // at the loopback inbounds on top of it only adds a redundant hop.
        if self.system_proxy_enabled() && !tun_enabled {
            let http_port = prepared.http_port.unwrap_or(DEFAULT_HTTP_PORT);
            let socks_port = prepared.socks_port.unwrap_or(DEFAULT_SOCKS_PORT);
            match system_proxy::enable(http_port, socks_port) {
                Ok(()) => self.system_proxy_applied.store(true, Ordering::SeqCst),
                Err(error) => {
                    let proxy_warning = format!(
                        "The proxy started, but the system proxy could not be enabled: {error}"
                    );
                    warning = Some(match warning.take() {
                        Some(existing) => format!("{existing} {proxy_warning}"),
                        None => proxy_warning,
                    });
                }
            }
        }

        // Persist the node the core is actually running under this engine, so
        // Proxies highlights it and a later engine switch can restore it.
        if let Some(key) = node_key.as_deref() {
            let _ = database.select_subscription_node_for_engine(subscription.id, engine, key);
        }
        let status = ProxyCoreStatus {
            running: true,
            engine: Some(engine.to_string()),
            pid: Some(child.id()),
            socks_port: prepared.socks_port,
            http_port: prepared.http_port,
            lan_socks_port: prepared.lan_socks_port,
            lan_http_port: prepared.lan_http_port,
            subscription_id: Some(subscription.id),
            node_key: node_key.clone(),
            node_name: prepared.node_name.clone(),
            uptime_seconds: Some(0),
            warning,
        };
        *self
            .last_traffic
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let mut slot = self.lock();
        if self.stop_generation.load(Ordering::SeqCst) != stop_marker {
            // A stop/restart raced this start. Never leave a child nobody
            // owns: it would keep the TUN device and nftables state alive.
            drop(slot);
            terminate_core(&mut child);
            let _ = fs::remove_file(&config_path);
            return Err("The core start was canceled by a stop request.".to_string());
        }
        *slot = Some(RunningCore {
            pid: child.id(),
            executable,
            engine: engine.to_string(),
            socks_port: prepared.socks_port,
            http_port: prepared.http_port,
            lan_socks_port: prepared.lan_socks_port,
            lan_http_port: prepared.lan_http_port,
            api_port: prepared.api_port,
            started_at: Instant::now(),
            subscription_id: subscription.id,
            node_key,
            node_name: prepared.node_name,
            hot_switch: prepared.hot_switch,
            child,
            config_path,
            log: core_log,
        });
        Ok(status)
    }

    /// Switches the running core to another node without restarting it.
    ///
    /// Returns `Ok(None)` when the running config cannot switch live (a full
    /// Xray config, or a node that is not in the generated outbound list), so
    /// the caller can fall back to a restart.
    pub fn switch_running_node(&self, node_key: &str) -> Result<Option<ProxyCoreStatus>, String> {
        let snapshot = {
            let running = self.lock();
            let Some(core) = running.as_ref() else {
                return Ok(None);
            };
            let Some(hot) = core.hot_switch.as_ref() else {
                return Ok(None);
            };
            let Some(node) = hot.nodes.iter().find(|node| node.key == node_key) else {
                return Ok(None);
            };
            if hot.selected_tag == node.tag {
                return Ok(Some(status_from(core)));
            }
            (
                core.pid,
                core.engine.clone(),
                core.executable.clone(),
                hot.api_port,
                hot.group.clone(),
                node.tag.clone(),
                node.name.clone(),
            )
        };
        let (pid, engine, executable, api_port, group, tag, name) = snapshot;

        // The command talks to the loopback API inbound; release the lock while
        // it runs so status polling keeps working.
        override_group(&engine, &executable, api_port, &group, &tag)?;

        let mut running = self.lock();
        if let Some(core) = running.as_mut() {
            if core.pid == pid {
                if let Some(hot) = core.hot_switch.as_mut() {
                    hot.selected_tag = tag;
                }
                core.node_key = Some(node_key.to_string());
                core.node_name = name;
                return Ok(Some(status_from(core)));
            }
        }
        Ok(None)
    }

    /// Applies a node switch after the selection was saved to the database.
    ///
    /// The boolean is `true` when the core had to be restarted because its
    /// config cannot switch nodes live.
    pub fn switch_to_node(
        &self,
        database: &Database,
        subscription_id: i64,
        node_key: &str,
    ) -> Result<(ProxyCoreStatus, bool), String> {
        let status = self.status();
        if !status.running {
            return Err("The proxy core is not running.".to_string());
        }
        if status.subscription_id != Some(subscription_id) {
            return Err("The proxy core is running a different subscription.".to_string());
        }
        if let Some(status) = self.switch_running_node(node_key)? {
            return Ok((status, false));
        }
        let status = self
            .reload_running_subscription(database)?
            .ok_or_else(|| "The proxy core stopped while switching nodes.".to_string())?;
        Ok((status, true))
    }

    /// Applies new configuration settings to the core that is currently
    /// running.
    ///
    /// Xray reads its config only at startup, so the process is restarted with
    /// the same subscription and node. Returns `None` when no core is running.
    pub fn reload_running_subscription(
        &self,
        database: &Database,
    ) -> Result<Option<ProxyCoreStatus>, String> {
        let status = self.status();
        if !status.running {
            return Ok(None);
        }
        let subscription_id = status
            .subscription_id
            .ok_or_else(|| "The running core is not tied to a subscription.".to_string())?;
        let subscription = database
            .subscriptions()
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|subscription| subscription.id == subscription_id)
            .ok_or_else(|| "The subscription used by the running core was removed.".to_string())?;
        let engine = status
            .engine
            .ok_or_else(|| "The running core does not name its engine.".to_string())?;

        self.start_subscription_with_engine(database, &subscription, &engine)
            .map(Some)
    }

    /// Saves new Xray settings and applies them to the running core.
    ///
    /// Returns a user-facing status message. If the restarted core cannot come
    /// up (for example TUN without `CAP_NET_ADMIN`), `previous` is saved again
    /// and a second restart is attempted, so the caller can keep showing the
    /// restored values.
    pub fn apply_settings(
        &self,
        database: &Database,
        previous: &XraySettings,
        next: &XraySettings,
    ) -> Result<String, String> {
        next.save(database)?;

        if !self.status().running {
            return Ok("Saved. The new settings apply the next time a core starts.".to_string());
        }

        // Options such as the unlock-recovery preference do not appear in the
        // generated config, so saving them must not interrupt the connection.
        if !previous.requires_core_restart(next) {
            return Ok("Saved. The change does not require a core restart.".to_string());
        }

        match self.reload_running_subscription(database) {
            Ok(Some(_)) => Ok(
                "Saved and applied. The running core was restarted with the new settings."
                    .to_string(),
            ),
            Ok(None) => {
                Ok("Saved. No core is running; the settings apply at the next start.".to_string())
            }
            Err(error) => {
                let restored = previous
                    .save(database)
                    .and_then(|()| self.reload_running_subscription(database).map(|_| ()));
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

    /// Gives the Xray binary the capabilities its TUN inbound needs.
    ///
    /// `pkexec` lets the desktop's polkit agent show the administrator prompt,
    /// so the app itself never runs as root. The capability is stored on the
    /// executable and survives app restarts, but has to be granted again after
    /// the core is updated to a new file.
    pub async fn grant_tun_privileges(&self, database: &Database) -> Result<(), String> {
        #[cfg(not(target_os = "linux"))]
        {
            let _ = database;
            Err(
                "TUN privileges are not granted through file capabilities on this platform."
                    .to_string(),
            )
        }

        #[cfg(target_os = "linux")]
        {
            let engine = database
                .selected_engine()
                .map_err(|error| error.to_string())?
                .unwrap_or_else(|| "xray".to_string());
            let executable = resolve_core_executable(database, &engine)?;
            if tun_capabilities_granted(&executable) {
                return Ok(());
            }
            let setcap = find_capability_tool("setcap").ok_or_else(|| {
                "setcap was not found. Install the libcap2-bin package first.".to_string()
            })?;

            let output = tokio::process::Command::new(
                find_capability_tool("pkexec").unwrap_or_else(|| PathBuf::from("pkexec")),
            )
            .arg(setcap)
                // SO_BINDTODEVICE (auto route) needs CAP_NET_RAW on top of the
                // CAP_NET_ADMIN required to create the interface and add routes.
                .arg("cap_net_admin,cap_net_raw+ep")
                .arg(&executable)
                .output()
                .await
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        format!(
                            "pkexec was not found. Run `sudo setcap cap_net_admin,cap_net_raw+ep {}` manually.",
                            executable.display()
                        )
                    } else {
                        format!("Could not run pkexec: {error}")
                    }
                })?;

            if output.status.success() {
                return Ok(());
            }

            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim();
            Err(if stderr.is_empty() {
                format!(
                    "Granting TUN capabilities failed: pkexec exited with {}.",
                    output.status
                )
            } else {
                format!("Granting TUN capabilities failed: {stderr}")
            })
        }
    }

    /// Starts a throwaway engine instance for a single node so it can be
    /// tested without disturbing the main proxy core.
    pub fn start_temporary_core(
        &self,
        database: &Database,
        subscription: &Subscription,
        node_key: &str,
    ) -> Result<TemporaryCore, String> {
        let engine = database
            .selected_engine()
            .map_err(|error| error.to_string())?
            .unwrap_or_else(|| "xray".to_string());
        let executable = resolve_core_executable(database, &engine)?;
        if subscription.raw_config.trim().is_empty() {
            return Err(
                "The subscription has no configuration yet. Refresh it before testing.".to_string(),
            );
        }

        let mixed_port = available_port(0, &[])?;
        // Only bind when the main TUN is actually running. Binding always would
        // also require CAP_NET_RAW on machines that never granted it.
        let bind_interface = self.status().running && XraySettings::load(database).tun_enabled;
        let config = match engine.as_str() {
            "xray" => {
                let http_port = available_port(0, &[mixed_port])?;
                // The test must exercise the same transport options as the real
                // core, otherwise a node can look healthy while the running core
                // cannot use it (for example when mux is enabled on a server
                // that rejects it).
                let settings = XraySettings::load(database);
                prepare_for_test_with_interface(
                    &subscription.raw_config,
                    Some(node_key),
                    mixed_port,
                    http_port,
                    &settings,
                    bind_interface,
                )?
                .config
            }
            "sing-box" => {
                let settings = SingBoxSettings::load(database);
                settings.validate()?;
                sing_box_config::prepare_for_test(
                    &subscription.raw_config,
                    Some(node_key),
                    mixed_port,
                    &settings,
                )?
                .config
            }
            "mihomo" => {
                let settings = MihomoSettings::load(database);
                settings.validate()?;
                mihomo_config::prepare_for_test(
                    &subscription.raw_config,
                    Some(node_key),
                    mixed_port,
                    &settings,
                )?
                .config
            }
            other => return Err(format!("Unknown proxy core engine: {other}")),
        };

        // The config path is fixed per engine so repeated tests reuse one file
        // instead of leaving a growing set of xray-test-* files. Serialize the
        // write/spawn/listen window so a second test cannot overwrite the file
        // before this core has parsed it.
        let _start_lock = TEMP_CORE_START_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let runtime_directory = runtime_directory()?;
        let config_path = temporary_config_path(&runtime_directory, &engine);
        let home_path = if engine == "mihomo" {
            let path = temporary_mihomo_home(&runtime_directory);
            fs::create_dir_all(&path).map_err(|error| {
                format!("Could not create the mihomo test home directory: {error}")
            })?;
            Some(path)
        } else {
            None
        };
        let (mut child, core_log) = spawn_core(
            &engine,
            &executable,
            &config,
            &config_path,
            home_path.as_deref(),
        )?;
        wait_until_running(&engine, &mut child, &core_log, &config_path)?;
        wait_for_listening(&engine, &mut child, mixed_port, &core_log, &config_path)?;

        Ok(TemporaryCore {
            child,
            socks_port: Some(mixed_port),
        })
    }

    pub fn stop(&self) {
        let core = {
            let mut running = self.lock();
            // Bump under the lock so a concurrent start can tell that this
            // stop happened before it installs its child.
            self.stop_generation.fetch_add(1, Ordering::SeqCst);
            running.take()
        };
        if let Some(mut core) = core {
            // Graceful first: a killed sing-box (or Xray) leaves its TUN
            // routes and nftables redirect rules behind, which breaks the
            // whole system's networking.
            terminate_core(&mut core.child);
            let _ = fs::remove_file(&core.config_path);
        }
        *self
            .last_traffic
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        if self.system_proxy_applied.swap(false, Ordering::SeqCst) {
            let _ = system_proxy::disable();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<RunningCore>> {
        self.running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for ProxyCoreService {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Stops a core process without skipping its cleanup.
///
/// All engines install network state while they run (a TUN interface, routes
/// and, with redirect support, nftables rules) and remove it in their own
/// shutdown path. On Unix `Child::kill` sends SIGKILL, which skips that path
/// and leaves the machine with rules pointing at a proxy that no longer
/// exists, so the core is asked to quit first. Only a core that ignores
/// SIGTERM for [`STOP_GRACE`] is killed.
fn terminate_core(child: &mut Child) {
    #[cfg(unix)]
    {
        // Safety: the child has not been reaped yet, so its pid still belongs
        // to this process.
        let signalled = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) } == 0;
        if signalled {
            let deadline = Instant::now() + STOP_GRACE;
            while Instant::now() < deadline {
                match child.try_wait() {
                    // Reaped by `try_wait`, so the process is gone and its
                    // TUN routes and firewall rules have been removed.
                    Ok(Some(_)) => return,
                    Ok(None) => thread::sleep(Duration::from_millis(25)),
                    Err(_) => break,
                }
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn status_from(core: &RunningCore) -> ProxyCoreStatus {
    ProxyCoreStatus {
        running: true,
        engine: Some(core.engine.clone()),
        pid: Some(core.pid),
        socks_port: core.socks_port,
        http_port: core.http_port,
        lan_socks_port: core.lan_socks_port,
        lan_http_port: core.lan_http_port,
        subscription_id: Some(core.subscription_id),
        node_key: core.node_key.clone(),
        node_name: core.node_name.clone(),
        uptime_seconds: Some(core.started_at.elapsed().as_secs()),
        warning: None,
    }
}

/// Resolves the node an engine will actually dial.
///
/// The selection is stored once per subscription and shared between engines;
/// after a switch it can name a node the new engine cannot run (for example a
/// ShadowsocksR node when sing-box is active). The first node the engine
/// supports is used then, matching what the Proxies page shows as selected.
///
/// A node the engine supports but cannot build is caught later by the config
/// builder; the caller learns the node that was used from the prepared config
/// and reports the substitution instead of trusting the returned key.
fn effective_node_key(subscription: &Subscription, engine: &str) -> Option<String> {
    let nodes = filter_nodes_for_engine(
        Some(engine),
        parse_subscription_nodes(&subscription.raw_config),
    );
    subscription
        .selected_node_key
        .clone()
        .filter(|key| nodes.iter().any(|node| &subscription_node_key(node) == key))
        .or_else(|| nodes.first().map(subscription_node_key))
}

/// The node the prepared config actually points its balancer or selector at.
///
/// [`effective_node_key`] only knows which protocols an engine supports. The
/// config builders additionally drop nodes they cannot build (removed
/// transports, incomplete Reality settings) and start the first runnable node
/// instead, so the requested key is not proof of what is running.
fn runtime_node_key(runtime: &PreparedRuntime) -> Option<String> {
    let hot = runtime.hot_switch.as_ref()?;
    hot.nodes
        .iter()
        .find(|node| node.tag == hot.selected_tag)
        .map(|node| node.key.clone())
}

/// Describes a start where the engine could not use the requested node.
///
/// Without this message the app would silently serve another node while the
/// Proxies page kept highlighting the requested one.
fn substitution_warning(
    engine: &str,
    requested: Option<&str>,
    actual_key: Option<&str>,
    actual_name: Option<&str>,
) -> Option<String> {
    let requested = requested?;
    let actual_key = actual_key?;
    if requested == actual_key {
        return None;
    }
    let name = actual_name.unwrap_or("another node");
    Some(format!(
        "The selected node cannot be run by {}. The core is using {name} instead.",
        engine_label(engine)
    ))
}

/// Prepares ports and config for the engine the user picked.
///
/// Nothing is stopped here: a config that cannot be built must leave an
/// already-running core untouched.
fn prepare_runtime(
    database: &Database,
    subscription: &Subscription,
    engine: &str,
    selected_node_key: Option<&str>,
) -> Result<(PreparedRuntime, PathBuf, bool), String> {
    let executable = resolve_core_executable(database, engine)?;
    if subscription.raw_config.trim().is_empty() {
        return Err(
            "The subscription has no configuration yet. Refresh it before starting.".to_string(),
        );
    }

    match engine {
        "xray" => {
            let settings = XraySettings::load(database);
            settings.validate()?;

            // Validate before disturbing a core that is already running.
            prepare_with_settings(
                &subscription.raw_config,
                selected_node_key,
                settings.local_socks_port,
                settings.local_http_port,
                lan_defaults(&settings),
                None,
                &settings,
            )?;

            let (socks_port, http_port) = if settings.dynamic_local_ports {
                let socks_port = dynamic_port(database, LAST_DYNAMIC_SOCKS_PORT_KEY, &[])?;
                let http_port = dynamic_port(database, LAST_DYNAMIC_HTTP_PORT_KEY, &[socks_port])?;
                (socks_port, http_port)
            } else {
                let socks_port = available_port(settings.local_socks_port, &[])?;
                let http_port = available_port(settings.local_http_port, &[socks_port])?;
                (socks_port, http_port)
            };
            let lan_ports = if settings.lan_enabled {
                let lan_socks_port =
                    available_lan_port(DEFAULT_LAN_SOCKS_PORT, &[socks_port, http_port])?;
                let lan_http_port = available_lan_port(
                    DEFAULT_LAN_HTTP_PORT,
                    &[socks_port, http_port, lan_socks_port],
                )?;
                Some((lan_socks_port, lan_http_port))
            } else {
                None
            };
            let mut reserved = vec![socks_port, http_port];
            if let Some((lan_socks, lan_http)) = lan_ports {
                reserved.push(lan_socks);
                reserved.push(lan_http);
            }
            let api_port = available_port(0, &reserved)?;
            let prepared = prepare_with_settings(
                &subscription.raw_config,
                selected_node_key,
                socks_port,
                http_port,
                lan_ports,
                Some(api_port),
                &settings,
            )?;
            let tun_enabled = settings.tun_enabled;
            Ok((runtime_from_xray(prepared), executable, tun_enabled))
        }
        "sing-box" => {
            let settings = SingBoxSettings::load(database);
            settings.validate()?;
            let mixed_port = if settings.dynamic_local_ports {
                let avoid = if settings.lan_enabled {
                    vec![settings.lan_port]
                } else {
                    Vec::new()
                };
                dynamic_port(database, LAST_DYNAMIC_MIXED_PORT_KEY, &avoid)?
            } else {
                available_port(settings.mixed_port, &[])?
            };
            let lan_port = if settings.lan_enabled {
                Some(available_lan_port(settings.lan_port, &[mixed_port])?)
            } else {
                None
            };
            let mut reserved = vec![mixed_port];
            if let Some(lan_port) = lan_port {
                reserved.push(lan_port);
            }
            let api_port = available_port(0, &reserved)?;
            let prepared = sing_box_config::prepare_with_settings(
                &subscription.raw_config,
                selected_node_key,
                mixed_port,
                lan_port,
                Some(api_port),
                &settings,
            )?;
            let tun_enabled = settings.tun_enabled;
            Ok((runtime_from_sing_box(prepared), executable, tun_enabled))
        }
        "mihomo" => {
            let settings = MihomoSettings::load(database);
            settings.validate()?;
            let mixed_port = if settings.dynamic_local_ports {
                let avoid = if settings.lan_enabled {
                    vec![settings.lan_port]
                } else {
                    Vec::new()
                };
                dynamic_port(database, LAST_DYNAMIC_MIHOMO_MIXED_PORT_KEY, &avoid)?
            } else {
                available_port(settings.mixed_port, &[])?
            };
            let lan_port = if settings.lan_enabled {
                Some(available_lan_port(settings.lan_port, &[mixed_port])?)
            } else {
                None
            };
            let mut reserved = vec![mixed_port];
            if let Some(lan_port) = lan_port {
                reserved.push(lan_port);
            }
            let api_port = available_port(0, &reserved)?;
            let prepared = mihomo_config::prepare_with_settings(
                &subscription.raw_config,
                selected_node_key,
                mixed_port,
                lan_port,
                Some(api_port),
                &settings,
            )?;
            let tun_enabled = settings.tun_enabled;
            Ok((runtime_from_mihomo(prepared), executable, tun_enabled))
        }
        other => Err(format!("Unknown proxy core engine: {other}")),
    }
}

fn runtime_from_xray(prepared: XrayPreparedConfig) -> PreparedRuntime {
    PreparedRuntime {
        config: prepared.config,
        socks_port: prepared.socks_port,
        http_port: prepared.http_port,
        lan_socks_port: prepared.lan_socks_port,
        lan_http_port: prepared.lan_http_port,
        node_name: prepared.node_name,
        api_port: prepared.api_port,
        hot_switch: prepared.hot_switch.map(live_switch_from_xray),
        fake_dns_takeover: prepared.fake_dns_takeover,
    }
}

fn runtime_from_sing_box(prepared: SingBoxPreparedConfig) -> PreparedRuntime {
    PreparedRuntime {
        config: prepared.config,
        socks_port: Some(prepared.mixed_port),
        http_port: Some(prepared.mixed_port),
        lan_socks_port: prepared.lan_port,
        lan_http_port: prepared.lan_port,
        node_name: prepared.node_name,
        api_port: prepared.api_port,
        hot_switch: prepared.hot_switch.map(live_switch_from_sing_box),
        fake_dns_takeover: None,
    }
}

fn runtime_from_mihomo(prepared: MihomoPreparedConfig) -> PreparedRuntime {
    PreparedRuntime {
        config: prepared.config,
        socks_port: Some(prepared.mixed_port),
        http_port: Some(prepared.mixed_port),
        lan_socks_port: prepared.lan_port,
        lan_http_port: prepared.lan_port,
        node_name: prepared.node_name,
        api_port: prepared.api_port,
        hot_switch: prepared.hot_switch.map(live_switch_from_mihomo),
        fake_dns_takeover: None,
    }
}

fn live_switch_from_xray(hot: HotSwitch) -> LiveSwitch {
    LiveSwitch {
        api_port: hot.api_port,
        group: hot.balancer,
        selected_tag: hot.selected_tag,
        nodes: hot
            .nodes
            .into_iter()
            .map(|node| LiveNode {
                key: node.key,
                name: node.name,
                tag: node.tag,
            })
            .collect(),
    }
}

fn live_switch_from_sing_box(hot: SingBoxHotSwitch) -> LiveSwitch {
    LiveSwitch {
        api_port: hot.api_port,
        group: hot.selector,
        selected_tag: hot.selected_tag,
        nodes: hot
            .nodes
            .into_iter()
            .map(|node| LiveNode {
                key: node.key,
                name: node.name,
                tag: node.tag,
            })
            .collect(),
    }
}

fn live_switch_from_mihomo(hot: MihomoHotSwitch) -> LiveSwitch {
    LiveSwitch {
        api_port: hot.api_port,
        group: hot.selector,
        selected_tag: hot.selected_tag,
        nodes: hot
            .nodes
            .into_iter()
            .map(|node| LiveNode {
                key: node.key,
                name: node.name,
                tag: node.tag,
            })
            .collect(),
    }
}

fn resolve_core_executable(database: &Database, engine: &str) -> Result<PathBuf, String> {
    let installs = database
        .core_installs()
        .map_err(|error| error.to_string())?;
    let install = installs
        .iter()
        .find(|install| install.selected && install.engine == engine)
        .or_else(|| installs.iter().find(|install| install.engine == engine))
        .ok_or_else(|| {
            format!(
                "No {} installation found. Install it from Settings first.",
                engine_label(engine)
            )
        })?;

    let executable = PathBuf::from(&install.executable_path);
    if !executable.is_file() {
        return Err(format!(
            "The {} executable is missing: {}",
            engine_label(engine),
            executable.display()
        ));
    }
    Ok(executable)
}

fn resolve_install_executable(
    database: &Database,
    engine: &str,
    channel: &str,
    version: &str,
) -> Result<PathBuf, String> {
    let installs = database
        .core_installs()
        .map_err(|error| error.to_string())?;
    let install = installs
        .iter()
        .find(|install| {
            install.engine == engine && install.channel == channel && install.version == version
        })
        .ok_or_else(|| {
            format!(
                "No {} installation found for {channel} {version}. Install it from Settings first.",
                engine_label(engine)
            )
        })?;

    let executable = PathBuf::from(&install.executable_path);
    if !executable.is_file() {
        return Err(format!(
            "The {} executable is missing: {}",
            engine_label(engine),
            executable.display()
        ));
    }
    Ok(executable)
}

fn engine_label(engine: &str) -> &'static str {
    match engine {
        "sing-box" => "sing-box",
        "mihomo" => "mihomo",
        _ => "Xray-core",
    }
}

fn engine_file_stem(engine: &str) -> &'static str {
    match engine {
        "sing-box" => "sing-box",
        "mihomo" => "mihomo",
        _ => "xray",
    }
}

/// mihomo reads YAML; the other engines read JSON.
fn config_extension(engine: &str) -> &'static str {
    if engine == "mihomo" {
        "yaml"
    } else {
        "json"
    }
}

/// Xray reports a missing TUN capability as a generic "operation not
/// permitted" while starting the inbound, so translate it into a hint that
/// names the actual fix. Any other failure is passed through untouched.
fn tun_error_hint(engine: &str, executable: &Path, tun_enabled: bool, error: String) -> String {
    if cfg!(target_os = "linux") && tun_enabled && error.contains("operation not permitted") {
        format!(
            "TUN mode needs the CAP_NET_ADMIN and CAP_NET_RAW capabilities. Open \
             Settings → {} and click \"Grant TUN permission\", or run `sudo setcap \
             cap_net_admin,cap_net_raw+ep {}`. ({error})",
            engine_label(engine),
            executable.display()
        )
    } else {
        error
    }
}

/// Locates `setcap` / `getcap` even when `/usr/sbin` is not on `PATH`.
#[cfg(target_os = "linux")]
fn find_capability_tool(name: &str) -> Option<PathBuf> {
    ["/usr/sbin", "/sbin", "/usr/bin", "/bin"]
        .into_iter()
        .map(|directory| Path::new(directory).join(name))
        .find(|candidate| candidate.is_file())
}

/// Whether the binary already carries both capabilities with the effective
/// bit. When `getcap` is unavailable the state cannot be inspected, so this
/// reports "granted" and lets startup surface its normal TUN error instead of
/// prompting on every start.
#[cfg(target_os = "linux")]
fn tun_capabilities_granted(executable: &Path) -> bool {
    let Some(getcap) = find_capability_tool("getcap") else {
        return true;
    };
    Command::new(getcap)
        .arg(executable)
        .output()
        .map(|output| capabilities_are_granted(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or(true)
}

/// `getcap` prints either `cap_net_admin,cap_net_raw+ep` or the `=ep` form
/// depending on the libcap version.
#[cfg(target_os = "linux")]
fn capabilities_are_granted(getcap_output: &str) -> bool {
    let effective = getcap_output.contains("+ep") || getcap_output.contains("=ep");
    getcap_output.contains("cap_net_admin") && getcap_output.contains("cap_net_raw") && effective
}

/// Grants TUN capabilities on demand.
///
/// Called before starting a core with TUN enabled. `pkexec` raises the
/// desktop's polkit prompt, so Debian asks for the administrator password the
/// first time a binary is used and again after every core upgrade, while
/// already-granted binaries start without any prompt.
#[cfg(target_os = "linux")]
fn ensure_tun_capabilities(executable: &Path) -> Result<(), String> {
    if tun_capabilities_granted(executable) {
        return Ok(());
    }
    let setcap = find_capability_tool("setcap").ok_or_else(|| {
        "setcap was not found. Install the libcap2-bin package first.".to_string()
    })?;
    let output =
        Command::new(find_capability_tool("pkexec").unwrap_or_else(|| PathBuf::from("pkexec")))
            .arg(setcap)
            .arg("cap_net_admin,cap_net_raw+ep")
            .arg(executable)
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    format!(
                "pkexec was not found. Run `sudo setcap cap_net_admin,cap_net_raw+ep {}` manually.",
                executable.display()
            )
                } else {
                    format!("Could not run pkexec: {error}")
                }
            })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    let detail = if stderr.is_empty() {
        format!("pkexec exited with {}", output.status)
    } else {
        stderr.to_string()
    };
    Err(format!(
        "TUN mode needs the CAP_NET_ADMIN and CAP_NET_RAW capabilities, but granting them failed: \
         {detail}. Run `sudo setcap cap_net_admin,cap_net_raw+ep {}` manually.",
        executable.display()
    ))
}

#[cfg(not(target_os = "linux"))]
fn ensure_tun_capabilities(_executable: &Path) -> Result<(), String> {
    Ok(())
}

/// Removes file capabilities previously granted to a core binary.
///
/// Called before an installation is deleted so its authorization does not
/// outlive the core row (for example when the executable lives outside the
/// managed storage directory). Removing capabilities requires CAP_SETFCAP,
/// so the desktop's polkit prompt is used when the binary carries any.
pub(crate) fn revoke_tun_capabilities(executable: &Path) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = executable;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        if !executable.is_file() {
            return Ok(());
        }
        let Some(getcap) = find_capability_tool("getcap") else {
            // Without getcap the capability state cannot be inspected; the
            // file is still removed below, which discards any capabilities.
            return Ok(());
        };
        let output = Command::new(&getcap)
            .arg(executable)
            .output()
            .map_err(|error| format!("Could not inspect TUN capabilities: {error}"))?;
        if String::from_utf8_lossy(&output.stdout).trim().is_empty() {
            return Ok(());
        }

        let setcap = find_capability_tool("setcap").ok_or_else(|| {
            "setcap was not found. Install the libcap2-bin package first.".to_string()
        })?;
        let pkexec = find_capability_tool("pkexec").unwrap_or_else(|| PathBuf::from("pkexec"));
        let output = Command::new(&pkexec)
            .arg(&setcap)
            .arg("-r")
            .arg(executable)
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    format!(
                        "pkexec was not found. Run `sudo setcap -r {}` manually.",
                        executable.display()
                    )
                } else {
                    format!("Could not run pkexec: {error}")
                }
            })?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        let detail = if stderr.is_empty() {
            format!("pkexec exited with {}", output.status)
        } else {
            stderr.to_string()
        };
        Err(format!(
            "Removing TUN capabilities failed: {detail}. Run `sudo setcap -r {}` manually.",
            executable.display()
        ))
    }
}

/// Polkit rule installed once so later starts do not ask for a password.
#[cfg(target_os = "linux")]
const RESOLVECTL_POLKIT_RULE: &str = "/etc/polkit-1/rules.d/49-cdx-resolved.rules";
/// Rule path used by older builds; removed alongside the current rule so an
/// upgrade does not leave a stale authorization behind.
#[cfg(target_os = "linux")]
const LEGACY_RESOLVECTL_POLKIT_RULE: &str = "/etc/polkit-1/rules.d/49-cloak-dx-resolved.rules";

/// Marker written after a successful authorization.
///
/// `/etc/polkit-1/rules.d` is not traversable by a normal user, so the app
/// cannot stat the rule file it installed. The marker in the user's own data
/// directory records that the authorization succeeded.
#[cfg(target_os = "linux")]
const FAKE_DNS_AUTH_MARKER: &str = "fake-dns-authorized";

/// Whether this Linux distribution is Arch or Arch-based.
///
/// The FakeDNS authorization row and its automatic takeover are exposed only
/// there; other distributions may still use Xray's TUN and FakeDNS, but the
/// app does not install the scoped resolve1 polkit rule for them.
#[cfg(target_os = "linux")]
pub(crate) fn is_arch_linux() -> bool {
    std::fs::read_to_string("/etc/os-release")
        .map(|contents| {
            contents.lines().any(|line| {
                let Some((key, value)) = line.split_once('=') else {
                    return false;
                };
                let value = value.trim().trim_matches('"');
                match key.trim() {
                    "ID" => value.eq_ignore_ascii_case("arch"),
                    "ID_LIKE" => value
                        .split_whitespace()
                        .any(|id| id.eq_ignore_ascii_case("arch")),
                    _ => false,
                }
            })
        })
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn is_arch_linux() -> bool {
    false
}

/// Points systemd-resolved at the TUN link so FakeDNS sees every query.
///
/// Authorization is explicit: the user installs the scoped polkit rule from
/// Settings → General. Starts never prompt for a password; without the rule
/// FakeDNS simply does not capture system DNS, and a warning tells the user
/// where to enable it.
///
/// Nothing has to be reverted: deleting the TUN device also removes the link's
/// per-link resolver configuration.
#[cfg(target_os = "linux")]
fn take_over_system_dns(interface: &str, dns: &str) -> Result<(), String> {
    if !is_arch_linux() {
        // The authorization UI is Arch-only; other distributions keep their
        // normal resolver instead of showing a warning they cannot act on.
        return Ok(());
    }
    if !fake_dns_authorized() {
        return Err(
            "FakeDNS system DNS takeover is not authorized. Open Settings → General and click \
             \"Authorize FakeDNS\", then restart the core."
                .to_string(),
        );
    }
    let resolvectl = find_capability_tool("resolvectl")
        .ok_or_else(|| "resolvectl was not found. FakeDNS needs systemd-resolved.".to_string())?;
    run_resolvectl_takeover(&resolvectl, interface, dns)
}

/// Whether the scoped systemd-resolved polkit rule was installed by the app.
///
/// The marker lives in the app data directory because the root-only rules
/// directory cannot be inspected by the desktop user.
#[cfg(target_os = "linux")]
pub(crate) fn fake_dns_authorized() -> bool {
    data_directory().join(FAKE_DNS_AUTH_MARKER).is_file()
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn fake_dns_authorized() -> bool {
    false
}

/// Installs the polkit rule that authorizes this user for resolved's per-link
/// DNS actions. Called from Settings → General; asks for the password once.
#[cfg(target_os = "linux")]
pub(crate) fn install_fake_dns_authorization() -> Result<(), String> {
    let rule = resolvectl_polkit_rule();
    // The here-doc delimiter is quoted, so the rule text is written verbatim.
    let script = format!(
        "mkdir -p /etc/polkit-1/rules.d && \
         cat > {RESOLVECTL_POLKIT_RULE} <<'CDX_RULE'\n{rule}\nCDX_RULE\n\
         rm -f {LEGACY_RESOLVECTL_POLKIT_RULE}"
    );
    run_pkexec_command(&script)?;
    let data_directory = data_directory();
    let _ = fs::create_dir_all(&data_directory);
    fs::write(data_directory.join(FAKE_DNS_AUTH_MARKER), b"1").map_err(|error| {
        format!("Authorization installed, but its local marker could not be written: {error}")
    })?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn install_fake_dns_authorization() -> Result<(), String> {
    Err("FakeDNS system DNS takeover is only available on Linux.".to_string())
}

/// Removes the polkit rule and the local authorization marker.
///
/// `rm -f` keeps this idempotent, so a marker left behind by an older install
/// can still be cleaned up when the rule file is already gone.
#[cfg(target_os = "linux")]
pub(crate) fn remove_fake_dns_authorization() -> Result<(), String> {
    run_pkexec_command(&format!(
        "rm -f {RESOLVECTL_POLKIT_RULE} {LEGACY_RESOLVECTL_POLKIT_RULE}"
    ))?;
    match fs::remove_file(data_directory().join(FAKE_DNS_AUTH_MARKER)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "Authorization removed, but its local marker could not be deleted: {error}"
        )),
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn remove_fake_dns_authorization() -> Result<(), String> {
    Err("FakeDNS system DNS takeover is only available on Linux.".to_string())
}

/// Subsequent starts: `resolvectl` is authorized by the installed polkit rule.
#[cfg(target_os = "linux")]
fn run_resolvectl_takeover(resolvectl: &Path, interface: &str, dns: &str) -> Result<(), String> {
    for args in [
        ["dns", interface, dns],
        ["domain", interface, "~."],
        ["default-route", interface, "true"],
    ] {
        let mut command = match find_capability_tool("timeout") {
            Some(timeout) => {
                let mut command = Command::new(timeout);
                command.arg("5").arg(resolvectl);
                command
            }
            None => Command::new(resolvectl),
        };
        let output = command
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("Could not run resolvectl: {error}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim();
            return Err(if stderr.is_empty() {
                format!("resolvectl {} exited with {}.", args[0], output.status)
            } else {
                format!("resolvectl {}: {stderr}", args[0])
            });
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_pkexec_command(script: &str) -> Result<(), String> {
    let pkexec = find_capability_tool("pkexec").unwrap_or_else(|| PathBuf::from("pkexec"));
    let output = Command::new(pkexec)
        .arg("/bin/sh")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "pkexec was not found. Install polkit to authorize FakeDNS.".to_string()
            } else {
                format!("Could not run pkexec: {error}")
            }
        })?;

    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    Err(if stderr.is_empty() {
        format!("pkexec exited with {}.", output.status)
    } else {
        stderr.to_string()
    })
}

/// Rule that authorizes the desktop user for resolved's three DNS actions.
///
/// Scoped to this user (or, if the name cannot be read, to an active local
/// session) and to the resolve1 actions, not to running arbitrary programs.
#[cfg(target_os = "linux")]
fn resolvectl_polkit_rule() -> String {
    let subject = match current_user_name() {
        Some(user)
            if user
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) =>
        {
            format!("subject.user == \"{user}\"")
        }
        _ => "subject.local && subject.active".to_string(),
    };
    let mut rule = String::from(
        "// Installed by cdx: allow the desktop user to point systemd-resolved\n\
         // at the TUN for FakeDNS without a password on every core start.\n",
    );
    rule.push_str("polkit.addRule(function(action, subject) {\n");
    rule.push_str("    if (");
    rule.push_str(&subject);
    rule.push_str(" &&\n");
    rule.push_str("        (action.id == \"org.freedesktop.resolve1.set-dns-servers\" ||\n");
    rule.push_str("         action.id == \"org.freedesktop.resolve1.set-domains\" ||\n");
    rule.push_str("         action.id == \"org.freedesktop.resolve1.set-default-route\" ||\n");
    rule.push_str("         action.id == \"org.freedesktop.resolve1.revert\")) {\n");
    rule.push_str("        return polkit.Result.YES;\n");
    rule.push_str("    }\n");
    rule.push_str("});\n");
    rule
}

#[cfg(target_os = "linux")]
fn current_user_name() -> Option<String> {
    // Safety: getuid is a side-effect-free libc lookup.
    let uid = unsafe { libc::getuid() };
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        fields.next()?; // password placeholder
        let id = fields.next()?.parse::<u32>().ok()?;
        (id == uid).then(|| name.to_string())
    })
}

#[cfg(not(target_os = "linux"))]
fn take_over_system_dns(_interface: &str, _dns: &str) -> Result<(), String> {
    Ok(())
}

fn wait_until_running(
    engine: &str,
    child: &mut Child,
    log: &CoreLog,
    config_path: &Path,
) -> Result<(), String> {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                log.join_readers();
                let log_tail = log.error_tail();
                let _ = fs::remove_file(config_path);
                return Err(if log_tail.is_empty() {
                    format!("{} exited immediately with {status}.", engine_label(engine))
                } else {
                    format!(
                        "{} exited immediately with {status}: {log_tail}",
                        engine_label(engine)
                    )
                });
            }
            Ok(None) if Instant::now() >= deadline => return Ok(()),
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                terminate_core(child);
                let _ = fs::remove_file(config_path);
                return Err(format!(
                    "Could not monitor the {} process: {error}",
                    engine_label(engine)
                ));
            }
        }
    }
}

struct CoreStartGuard<'a>(&'a AtomicBool);

impl<'a> CoreStartGuard<'a> {
    fn acquire(flag: &'a AtomicBool) -> Result<Self, String> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| Self(flag))
            .map_err(|_| "A core start is already in progress.".to_string())
    }
}

impl Drop for CoreStartGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn spawn_core(
    engine: &str,
    executable: &Path,
    config: &serde_json::Value,
    config_path: &Path,
    home_directory: Option<&Path>,
) -> Result<(Child, CoreLog), String> {
    // The generated config carries node credentials, so it must not be
    // world-readable like a default `fs::write` would leave it.
    let serialized = if engine == "mihomo" {
        serde_yaml::to_string(config)
            .map_err(|error| error.to_string())?
            .into_bytes()
    } else {
        serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?
    };
    write_private(config_path, &serialized).map_err(|error| {
        format!(
            "Could not write the {} config: {error}",
            engine_label(engine)
        )
    })?;

    let mut command = Command::new(executable);
    if engine == "mihomo" {
        // mihomo uses its home directory to find the geodata files and write
        // its cache database, and reads the Clash YAML config via `-f`. The
        // main core shares the geodata folder; temporary test cores pass their
        // own private home directory.
        let geodata_directory;
        let home = match home_directory {
            Some(home) => home,
            None => {
                geodata_directory = geo_asset_directory();
                let _ = fs::create_dir_all(&geodata_directory);
                // The shared files use the lowercase names the other engines
                // expect, while mihomo looks for `GeoIP.dat` / `GeoSite.dat` on
                // case-sensitive filesystems. Point the capitalized names at
                // the same files so both engines can share one download.
                ensure_mihomo_geodata_aliases(&geodata_directory);
                geodata_directory.as_path()
            }
        };
        command.arg("-d").arg(home).arg("-f").arg(config_path);
    } else {
        command.arg("run").arg("-c").arg(config_path);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if engine == "xray" {
        // GeoIP/GeoSite files managed in Settings live in one shared folder.
        command.env("XRAY_LOCATION_ASSET", geo_asset_directory());
    }
    let mut child = command.spawn().map_err(|error| {
        let _ = fs::remove_file(config_path);
        format!(
            "Could not start {} at {}: {error}",
            engine_label(engine),
            executable.display()
        )
    })?;
    let log = CoreLog::new();
    if let Some(stdout) = child.stdout.take() {
        log.attach(stdout);
    }
    if let Some(stderr) = child.stderr.take() {
        log.attach(stderr);
    }
    Ok((child, log))
}

fn ensure_mihomo_geodata_aliases(directory: &Path) {
    for (lowercase, capitalized) in [("geoip.dat", "GeoIP.dat"), ("geosite.dat", "GeoSite.dat")] {
        let source = directory.join(lowercase);
        let alias = directory.join(capitalized);
        if !source.is_file() || alias.exists() {
            continue;
        }
        #[cfg(unix)]
        {
            if std::os::unix::fs::symlink(lowercase, &alias).is_err() {
                let _ = fs::copy(&source, &alias);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = fs::copy(&source, &alias);
        }
    }
}

/// Points the running core's group at one node without restarting it.
fn override_group(
    engine: &str,
    executable: &Path,
    api_port: u16,
    group: &str,
    tag: &str,
) -> Result<(), String> {
    if engine == "sing-box" || engine == "mihomo" {
        let body = serde_json::to_vec(&serde_json::json!({"name": tag}))
            .map_err(|error| error.to_string())?;
        let path = format!("/proxies/{group}");
        clash_api_request(api_port, "PUT", &path, Some(&body)).map(|_| ())
    } else {
        override_balancer(executable, api_port, group, tag)
    }
}

/// Points the Xray balancer at one node using `xray api bo`, so no connection
/// is interrupted and the process is not restarted.
fn override_balancer(
    executable: &Path,
    api_port: u16,
    balancer: &str,
    tag: &str,
) -> Result<(), String> {
    let output = Command::new(executable)
        .args(["api", "bo", "-s", &format!("127.0.0.1:{api_port}")])
        .arg("-b")
        .arg(balancer)
        .arg(tag)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Could not run the Xray API: {error}"))?;

    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    Err(if stderr.is_empty() {
        format!("xray api bo exited with {}.", output.status)
    } else {
        stderr.to_string()
    })
}

/// Minimal HTTP/1.1 client for a core's loopback Clash API.
///
/// The responses are tiny JSON documents (or an empty 204), and keeping this
/// local avoids adding an HTTP server dependency to the sync core service.
fn clash_api_request(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| format!("Could not reach the core API: {error}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("Could not write to the core API: {error}"))?;
    if let Some(body) = body {
        stream
            .write_all(body)
            .map_err(|error| format!("Could not write to the core API: {error}"))?;
    }

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|error| format!("Could not read from the core API: {error}"))?;
    let header_end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "The core API returned an incomplete response.".to_string())?;
    let headers = String::from_utf8_lossy(&response[..header_end]);
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "The core API returned an invalid status line.".to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "The core API returned HTTP {status} for {method} {path}."
        ));
    }
    let body = &response[header_end + 4..];
    // Go's HTTP server streams JSON responses with chunked encoding, which the
    // minimal client has to unwrap before serde can read it.
    let chunked = headers.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
        })
    });
    if chunked {
        decode_chunked(body)
    } else {
        Ok(body.to_vec())
    }
}

/// Removes HTTP chunked framing from a response body.
fn decode_chunked(mut input: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    loop {
        let line_end = input
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| "The core API returned a truncated chunk.".to_string())?;
        let size = std::str::from_utf8(&input[..line_end])
            .ok()
            .and_then(|line| line.split(';').next())
            .and_then(|size| usize::from_str_radix(size.trim(), 16).ok())
            .ok_or_else(|| "The core API returned an invalid chunk size.".to_string())?;
        input = &input[line_end + 2..];
        if size == 0 {
            return Ok(output);
        }
        if input.len() < size {
            return Err("The core API returned a truncated chunk.".to_string());
        }
        output.extend_from_slice(&input[..size]);
        input = &input[size..];
        if let Some(rest) = input.strip_prefix(b"\r\n".as_slice()) {
            input = rest;
        }
    }
}

fn clash_connection_totals(api_port: u16) -> Option<(u64, u64)> {
    let body = clash_api_request(api_port, "GET", "/connections", None).ok()?;
    let value: Value = serde_json::from_slice(&body).ok()?;
    let uplink = value.get("uploadTotal")?.as_u64()?;
    let downlink = value.get("downloadTotal")?.as_u64()?;
    Some((uplink, downlink))
}

fn wait_for_listening(
    engine: &str,
    child: &mut Child,
    port: u16,
    log: &CoreLog,
    config_path: &Path,
) -> Result<(), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + PORT_WAIT_TIMEOUT;
    loop {
        if TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok() {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            log.join_readers();
            let log_tail = log.error_tail();
            let _ = fs::remove_file(config_path);
            return Err(if log_tail.is_empty() {
                format!(
                    "{} exited before opening its proxy port with {status}.",
                    engine_label(engine)
                )
            } else {
                format!(
                    "{} exited before opening its proxy port: {log_tail}",
                    engine_label(engine)
                )
            });
        }
        if Instant::now() >= deadline {
            // The log tail says whether the core was still initializing (for
            // example stuck on TUN/nftables state) or had already failed.
            let log_tail = log.error_tail();
            terminate_core(child);
            let _ = fs::remove_file(config_path);
            return Err(if log_tail.is_empty() {
                format!(
                    "{} did not open its local proxy port in time.",
                    engine_label(engine)
                )
            } else {
                format!(
                    "{} did not open its local proxy port in time: {log_tail}",
                    engine_label(engine)
                )
            });
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
fn unique_suffix() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{}-{nanos}-{sequence}", std::process::id())
}

/// Finds a core process working from this app's runtime directory.
///
/// Both engines receive `-c <runtime>/<engine>-config.json`, and that path is
/// unique to a data directory, so the command line is enough to tell a core
/// started by another app window (or one left running by a crashed window)
/// apart from unrelated processes.
#[cfg(target_os = "linux")]
fn foreign_core(runtime_directory: &Path, own_pid: Option<u32>) -> Option<(u32, String)> {
    let mut pids = fs::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
        })
        .collect::<Vec<_>>();
    pids.sort_unstable();
    for pid in pids {
        if own_pid == Some(pid) {
            continue;
        }
        let Ok(arguments) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        for argument in arguments.split(|byte| *byte == 0) {
            let Some(argument) = std::str::from_utf8(argument).ok() else {
                continue;
            };
            let config = Path::new(argument);
            if config.parent() != Some(runtime_directory) {
                continue;
            }
            let Some(name) = config.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            // Temporary test cores end in `-test-<id>.json`, so this suffix
            // only matches the main core. mihomo writes its config as YAML.
            let Some(engine) = name
                .strip_suffix("-config.json")
                .or_else(|| name.strip_suffix("-config.yaml"))
            else {
                continue;
            };
            if engine == "sing-box" || engine == "xray" || engine == "mihomo" {
                // A viewer or editor that merely has the config path open is
                // not a running core. Require the process to actually be the
                // engine binary (argv[0] or /proc/<pid>/exe).
                let expected = engine_file_stem(engine);
                let command_name = arguments
                    .split(|byte| *byte == 0)
                    .next()
                    .and_then(|argument| std::str::from_utf8(argument).ok())
                    .and_then(|argument| Path::new(argument).file_name())
                    .and_then(|name| name.to_str());
                let executable_name =
                    fs::read_link(format!("/proc/{pid}/exe"))
                        .ok()
                        .and_then(|path| {
                            path.file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                        });
                if command_name != Some(expected) && executable_name.as_deref() != Some(expected) {
                    continue;
                }
                return Some((pid, engine.to_string()));
            }
        }
    }
    None
}

/// Only Linux runs the cores that install a TUN device from a shared runtime
/// directory; other platforms keep the local behavior.
#[cfg(not(target_os = "linux"))]
fn foreign_core(_runtime_directory: &Path, _own_pid: Option<u32>) -> Option<(u32, String)> {
    None
}

fn trim_log_tail(content: &str) -> String {
    // Cores color their output, and a log that two processes have written
    // through a truncated file contains NUL padding. Neither belongs in an
    // error shown in the app.
    let content = strip_ansi(&content.replace('\0', ""));
    let mut tail = content.trim().chars().rev().take(2000).collect::<Vec<_>>();
    tail.reverse();
    tail.into_iter().collect()
}

/// Drops ANSI escape sequences (colors, erase-line and the like) so a core log
/// can be shown as plain text.
fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut characters = input.chars().peekable();
    while let Some(character) = characters.next() {
        if character != '\u{1b}' {
            output.push(character);
            continue;
        }
        match characters.next() {
            // CSI sequences end with a byte in the `@`..=`~` range.
            Some('[') => {
                for next in characters.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            // OSC sequences end with BEL or ST (`ESC \`).
            Some(']') => {
                while let Some(next) = characters.next() {
                    if next == '\u{7}' {
                        break;
                    }
                    if next == '\u{1b}' {
                        if characters.peek() == Some(&'\\') {
                            characters.next();
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    output
}

/// Sums the inbound traffic counters from `xray api statsquery` output.
///
/// Xray omits counters that are still zero, encodes 64-bit integers as JSON
/// strings, and also counts its own API inbound, which would otherwise show up
/// as dashboard traffic.
fn parse_traffic_counters(output: &[u8]) -> Option<(u64, u64)> {
    let value: Value = serde_json::from_slice(output).ok()?;
    let stats = match value.get("stat") {
        Some(Value::Array(stats)) => stats.as_slice(),
        Some(_) => return None,
        // Xray omits the field entirely when no counter has been recorded.
        None => return Some((0, 0)),
    };

    let mut uplink = 0;
    let mut downlink = 0;
    for stat in stats {
        let Some(name) = stat.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(traffic) = name.strip_prefix("inbound>>>") else {
            continue;
        };
        if traffic.starts_with("api>>>") {
            continue;
        }
        let Some(counter) = stat.get("value").and_then(counter_value) else {
            continue;
        };
        if traffic.ends_with(">>>traffic>>>uplink") {
            uplink += counter;
        } else if traffic.ends_with(">>>traffic>>>downlink") {
            downlink += counter;
        }
    }
    Some((uplink, downlink))
}

fn counter_value(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
}

/// Converts two cumulative counter readings into bytes per second. A counter
/// that went backwards means the core was restarted, so report no traffic
/// rather than a wrapped-around spike.
fn counter_rate(current: u64, previous: u64, elapsed_seconds: f64) -> u64 {
    let delta = current.saturating_sub(previous);
    if delta == 0 || elapsed_seconds <= 0.0 {
        return 0;
    }
    (delta as f64 / elapsed_seconds).round() as u64
}

/// Best-effort LAN address other devices can use to reach this machine.
///
/// Connecting a UDP socket does not send a packet; it only asks the OS which
/// source address it would use, which is the address LAN clients should dial.
pub fn local_lan_ipv4() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("8.8.8.8", 80)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(address) if !address.is_loopback() && !address.is_unspecified() => {
            Some(address)
        }
        _ => None,
    }
}

fn available_port(preferred: u16, avoid: &[u16]) -> Result<u16, String> {
    available_port_on("127.0.0.1", preferred, avoid)
}

fn stored_port(database: &Database, key: &str) -> Option<u16> {
    database
        .get_setting(key)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<u16>().ok())
}

/// Dynamic SOCKS/HTTP ports remembered from the last Xray start.
///
/// The settings form shows these while the core is stopped, so the fields keep
/// displaying the port the previous run actually bound instead of the configured
/// fallback.
pub fn last_dynamic_xray_ports(database: &Database) -> (Option<u16>, Option<u16>) {
    (
        stored_port(database, LAST_DYNAMIC_SOCKS_PORT_KEY),
        stored_port(database, LAST_DYNAMIC_HTTP_PORT_KEY),
    )
}

/// Dynamic mixed port remembered from the last sing-box start.
pub fn last_dynamic_mixed_port(database: &Database) -> Option<u16> {
    stored_port(database, LAST_DYNAMIC_MIXED_PORT_KEY)
}

/// Dynamic mixed port remembered from the last mihomo start.
pub fn last_dynamic_mihomo_mixed_port(database: &Database) -> Option<u16> {
    stored_port(database, LAST_DYNAMIC_MIHOMO_MIXED_PORT_KEY)
}

/// Picks a fresh ephemeral loopback port and remembers it so the next core
/// start does not reuse the same port.
fn dynamic_port(database: &Database, key: &str, avoid: &[u16]) -> Result<u16, String> {
    let last = database
        .get_setting(key)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<u16>().ok());
    for _ in 0..32 {
        let port = available_port(0, avoid)?;
        if Some(port) == last {
            continue;
        }
        database
            .set_setting(key, &port.to_string())
            .map_err(|error| format!("Could not remember the dynamic proxy port: {error}"))?;
        return Ok(port);
    }
    Err("Could not choose a new dynamic proxy port.".to_string())
}

/// LAN inbounds bind every interface, so a port that is only free on loopback
/// is not enough.
fn available_lan_port(preferred: u16, avoid: &[u16]) -> Result<u16, String> {
    available_port_on("0.0.0.0", preferred, avoid)
}

fn available_port_on(address: &str, preferred: u16, avoid: &[u16]) -> Result<u16, String> {
    if preferred != 0 {
        if let Some(port) = bind_free_port(address, preferred, avoid)? {
            return Ok(port);
        }
    }
    for _ in 0..20 {
        if let Some(port) = bind_free_port(address, 0, avoid)? {
            return Ok(port);
        }
    }
    Err("Could not reserve a local port for the proxy core.".to_string())
}

fn bind_free_port(address: &str, port: u16, avoid: &[u16]) -> Result<Option<u16>, String> {
    let listener = match TcpListener::bind((address, port)) {
        Ok(listener) => listener,
        Err(_) => return Ok(None),
    };
    let bound = listener
        .local_addr()
        .map_err(|error| format!("Could not inspect the reserved port: {error}"))?
        .port();
    if avoid.contains(&bound) {
        return Ok(None);
    }
    Ok(Some(bound))
}

/// The LAN ports used for config validation before the real ports are picked.
fn lan_defaults(settings: &XraySettings) -> Option<(u16, u16)> {
    settings
        .lan_enabled
        .then_some((DEFAULT_LAN_SOCKS_PORT, DEFAULT_LAN_HTTP_PORT))
}

fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(contents)
}

/// Removes log and per-run test files left by older builds.
///
/// New builds keep core logs in memory and reuse one fixed test config per
/// engine (`xray-test.json`, etc.), so the old `*.log` files and unique
/// `*-test-<pid>-...` files are dead weight. The patterns deliberately do not
/// match the current fixed files or main configs.
pub fn cleanup_legacy_runtime_files() {
    let Ok(directory) = runtime_directory() else {
        return;
    };
    let Ok(entries) = fs::read_dir(&directory) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        let legacy_log = matches!(name.as_ref(), "xray.log" | "sing-box.log" | "mihomo.log");
        let legacy_test = ["xray-test-", "sing-box-test-", "mihomo-test-"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && (name.ends_with(".json") || name.ends_with(".yaml") || name.ends_with(".log"));
        let legacy_home = name.starts_with("mihomo-home-");
        if legacy_log || legacy_test {
            let _ = fs::remove_file(entry.path());
        } else if legacy_home {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub(crate) fn runtime_directory() -> Result<PathBuf, String> {
    let directory = data_directory().join("runtime");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Could not create the runtime directory: {error}"))?;
    // Runtime files hold node credentials and the core config; keep the
    // directory private to this user.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("Could not secure the runtime directory: {error}"))?;
    }
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_start_guard_rejects_overlap_and_releases_after_drop() {
        let flag = AtomicBool::new(false);
        let guard = CoreStartGuard::acquire(&flag).unwrap();

        assert!(CoreStartGuard::acquire(&flag).is_err());
        drop(guard);
        assert!(CoreStartGuard::acquire(&flag).is_ok());
    }

    #[test]
    fn a_prepared_core_reports_the_node_it_fell_back_to() {
        let runtime = PreparedRuntime {
            config: Value::Null,
            socks_port: Some(2080),
            http_port: Some(2081),
            lan_socks_port: None,
            lan_http_port: None,
            node_name: Some("Reality".to_string()),
            api_port: Some(10085),
            hot_switch: Some(LiveSwitch {
                api_port: 10085,
                group: "cloak-balancer".to_string(),
                selected_tag: "cloak-node-1".to_string(),
                nodes: vec![
                    LiveNode {
                        key: "first".to_string(),
                        name: Some("First".to_string()),
                        tag: "cloak-node-0".to_string(),
                    },
                    LiveNode {
                        key: "second".to_string(),
                        name: Some("Reality".to_string()),
                        tag: "cloak-node-1".to_string(),
                    },
                ],
            }),
            fake_dns_takeover: None,
        };

        assert_eq!(runtime_node_key(&runtime).as_deref(), Some("second"));
        assert_eq!(
            substitution_warning(
                "xray",
                Some("first"),
                runtime_node_key(&runtime).as_deref(),
                runtime.node_name.as_deref(),
            )
            .as_deref(),
            Some(
                "The selected node cannot be run by Xray-core. The core is using Reality instead."
            )
        );
    }

    #[test]
    fn starting_the_requested_node_needs_no_warning() {
        assert!(
            substitution_warning("sing-box", Some("same"), Some("same"), Some("Node")).is_none()
        );
        assert!(substitution_warning("xray", Some("requested"), None, None).is_none());
    }

    #[test]
    fn a_new_service_is_idle() {
        let service = ProxyCoreService::new();

        assert_eq!(service.status(), ProxyCoreStatus::default());
        service.stop();
        assert_eq!(service.status(), ProxyCoreStatus::default());
    }

    /// A core has to see SIGTERM, otherwise sing-box keeps its TUN routes and
    /// nftables redirect rules after the app stops it and the machine loses
    /// its network.
    #[cfg(unix)]
    #[test]
    fn stopping_a_core_asks_it_to_shut_down_before_killing_it() {
        let suffix = unique_suffix();
        let ready = std::env::temp_dir().join(format!("cdx-sigterm-{suffix}.ready"));
        let marker = std::env::temp_dir().join(format!("cdx-sigterm-{suffix}.marker"));
        let _ = fs::remove_file(&ready);
        let _ = fs::remove_file(&marker);
        // The trap only exists once the shell has run the command, so the
        // test waits for `ready` before signalling. Without that wait the
        // shell can still die from the default SIGTERM action.
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "trap 'touch {}; exit 0' TERM; touch {}; while :; do sleep 0.02; done",
                marker.display(),
                ready.display()
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.is_file() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(ready.is_file(), "the test shell never became ready");

        terminate_core(&mut child);

        assert!(
            marker.is_file(),
            "the core was killed without a chance to clean up"
        );
        let _ = fs::remove_file(ready);
        let _ = fs::remove_file(marker);
    }

    #[test]
    fn tun_capabilities_need_both_names_and_the_effective_bit() {
        assert!(capabilities_are_granted(
            "/path/sing-box cap_net_admin,cap_net_raw+ep\n"
        ));
        assert!(capabilities_are_granted(
            "/path/sing-box = cap_net_admin,cap_net_raw+ep\n"
        ));
        assert!(capabilities_are_granted(
            "/path/sing-box cap_net_admin=ep cap_net_raw=ep\n"
        ));
        assert!(!capabilities_are_granted("/path/sing-box\n"));
        assert!(!capabilities_are_granted(
            "/path/sing-box cap_net_admin+ep\n"
        ));
        assert!(!capabilities_are_granted(
            "/path/sing-box cap_net_admin,cap_net_raw+p\n"
        ));
    }

    #[test]
    fn statsquery_counters_are_summed_across_inbounds() {
        let output = br#"{
            "stat": [
                {"name": "inbound>>>socks>>>traffic>>>uplink", "value": "1000"},
                {"name": "inbound>>>http>>>traffic>>>uplink", "value": 24},
                {"name": "inbound>>>socks>>>traffic>>>downlink", "value": "4096"},
                {"name": "inbound>>>api>>>traffic>>>uplink", "value": "7"},
                {"name": "inbound>>>api>>>traffic>>>downlink", "value": "9"},
                {"name": "outbound>>>direct>>>traffic>>>uplink", "value": "555"},
                {"name": "inbound>>>http>>>traffic>>>downlink"}
            ]
        }"#;

        assert_eq!(parse_traffic_counters(output), Some((1024, 4096)));
    }

    #[test]
    fn empty_statsquery_output_counts_as_no_traffic() {
        assert_eq!(parse_traffic_counters(br#"{}"#), Some((0, 0)));
        assert_eq!(parse_traffic_counters(br#"{"stat": []}"#), Some((0, 0)));
        assert_eq!(parse_traffic_counters(b"not json"), None);
    }

    #[test]
    fn chunked_responses_are_unwrapped_before_json_parsing() {
        let body = b"1a\r\n{\"uploadTotal\": 1, \"downlo\r\n1f\r\nadTotal\": 2, \"connections\": []}\r\n0\r\n\r\n";
        assert_eq!(
            decode_chunked(body).as_deref(),
            Ok(&br#"{"uploadTotal": 1, "downloadTotal": 2, "connections": []}"#[..])
        );
        assert!(decode_chunked(b"5\r\nhello").is_err());
    }

    #[test]
    fn counter_rates_handle_elapsed_time_and_resets() {
        assert_eq!(counter_rate(2000, 1000, 2.0), 500);
        assert_eq!(counter_rate(1000, 1000, 2.0), 0);
        assert_eq!(counter_rate(10, 5000, 2.0), 0);
        assert_eq!(counter_rate(2000, 1000, 0.0), 0);
    }

    #[test]
    fn resolves_a_free_port_that_differs_from_the_avoided_one() {
        let first = available_port(0, &[]).unwrap();
        let second = available_port(0, &[first]).unwrap();

        assert_ne!(first, second);
    }

    #[test]
    fn dynamic_ports_are_remembered_and_change_each_time() {
        let database = Database::in_memory().unwrap();
        let key = "test_dynamic_port";
        let first = dynamic_port(&database, key, &[]).unwrap();
        let second = dynamic_port(&database, key, &[]).unwrap();

        assert_ne!(first, second);
        assert_eq!(
            database.get_setting(key).unwrap().as_deref(),
            Some(second.to_string().as_str())
        );
    }

    #[test]
    fn last_dynamic_ports_are_read_back_for_the_settings_form() {
        let database = Database::in_memory().unwrap();
        database
            .set_setting(LAST_DYNAMIC_SOCKS_PORT_KEY, "41001")
            .unwrap();
        database
            .set_setting(LAST_DYNAMIC_HTTP_PORT_KEY, "41002")
            .unwrap();
        database
            .set_setting(LAST_DYNAMIC_MIXED_PORT_KEY, "41003")
            .unwrap();

        assert_eq!(
            last_dynamic_xray_ports(&database),
            (Some(41001), Some(41002))
        );
        assert_eq!(last_dynamic_mixed_port(&database), Some(41003));
    }

    #[test]
    fn system_proxy_is_enabled_by_default() {
        assert!(ProxyCoreService::new().system_proxy_enabled());
    }

    #[test]
    fn tun_permission_errors_get_an_actionable_hint() {
        let executable = PathBuf::from("/opt/xray/xray");
        let hint = tun_error_hint(
            "xray",
            &executable,
            true,
            "Xray-core exited immediately with exit status: 1: operation not permitted".to_string(),
        );

        assert!(hint.contains("CAP_NET_ADMIN"));
        assert!(hint.contains("CAP_NET_RAW"));
        assert!(hint.contains("Grant TUN permission"));
        assert!(hint.contains("setcap"));
        assert!(hint.contains("/opt/xray/xray"));

        let unrelated = "Xray-core exited immediately with exit status: 1".to_string();
        assert_eq!(
            tun_error_hint("xray", &executable, true, unrelated.clone()),
            unrelated
        );
        assert_eq!(
            tun_error_hint(
                "xray",
                &executable,
                false,
                "operation not permitted".to_string()
            ),
            "operation not permitted"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_resolvectl_polkit_rule_is_scoped_and_safe_to_embed() {
        let rule = resolvectl_polkit_rule();
        assert!(rule.contains("org.freedesktop.resolve1.set-dns-servers"));
        assert!(rule.contains("org.freedesktop.resolve1.set-domains"));
        assert!(rule.contains("org.freedesktop.resolve1.set-default-route"));
        assert!(rule.contains("polkit.Result.YES"));
        assert!(rule.contains("subject."));
        // Embedded in a quoted here-doc, so no shell interpolation may survive.
        assert!(!rule.contains('$'));
    }

    #[test]
    fn core_log_tails_are_plain_text() {
        let content = concat!(
            "\u{1b}[36mINFO\u{1b}[0m inbound/tun[tun-in]: started\n",
            "\0\0\0\u{1b}[31mFATAL\u{1b}[0m start service: initialize cache-file: timeout\n",
        );

        assert_eq!(
            trim_log_tail(content),
            "INFO inbound/tun[tun-in]: started\nFATAL start service: initialize cache-file: timeout"
        );
    }

    #[test]
    fn core_logs_are_kept_in_memory() {
        let log = CoreLog::new();
        log.attach(std::io::Cursor::new(b"first line\nsecond line\n".to_vec()));
        log.join_readers();

        assert_eq!(log.error_tail(), "first line\nsecond line");
        assert_eq!(log.page_text(), "first line\nsecond line");
    }
}
