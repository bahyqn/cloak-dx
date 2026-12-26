use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct Subscription {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub auto_update: bool,
    pub update_interval: String,
    pub user_agent: String,
    pub raw_config: String,
    pub upload: String,
    pub download: String,
    pub total: String,
    pub expire_at: Option<i64>,
    pub reset_at: Option<i64>,
    pub last_updated: Option<String>,
    pub node_count: u32,
    pub usable_node_count: u32,
    pub selected: bool,
    pub selected_node_key: Option<String>,
}

/// One stored speed-test result for a node and a specific test site.
///
/// Cloudflare and Speedtest.net results are kept apart, so switching the site
/// select shows that site's last measurement instead of mixing the two.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeSpeedResult {
    pub node_key: String,
    pub provider: String,
    pub download_mbps: Option<f64>,
    pub upload_mbps: Option<f64>,
    /// Cloudflare AIM grades (0 = Bad … 4 = Great).
    pub quality_streaming: Option<u8>,
    pub quality_gaming: Option<u8>,
    pub quality_rtc: Option<u8>,
    /// Speedtest.net quality grades (0 = Bad … 4 = Great).
    pub quality_browsing: Option<u8>,
    pub quality_video_call: Option<u8>,
}

impl NodeSpeedResult {
    /// Cloudflare's three AIM grades, when the row stored all of them.
    pub fn cloudflare_quality(&self) -> Option<(u8, u8, u8)> {
        Some((
            self.quality_streaming?,
            self.quality_gaming?,
            self.quality_rtc?,
        ))
    }

    /// Speedtest.net's four grades, when the row stored all of them.
    pub fn speedtest_quality(&self) -> Option<(u8, u8, u8, u8)> {
        Some((
            self.quality_browsing?,
            self.quality_gaming?,
            self.quality_streaming?,
            self.quality_video_call?,
        ))
    }
}

/// Quality grades written by a speed test, tagged with the site that produced
/// them so the database can keep the two column sets apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeedQualityRecord {
    Cloudflare {
        streaming: u8,
        gaming: u8,
        rtc: u8,
    },
    Speedtest {
        browsing: u8,
        gaming: u8,
        streaming: u8,
        video_call: u8,
    },
}

/// One named failover chain.
///
/// `nodes` is ordered: the first entry is the primary node and the rest are
/// backups. `active` marks the group the monitor follows for its subscription.
#[derive(Clone, Debug, PartialEq)]
pub struct FailoverGroup {
    pub id: i64,
    pub name: String,
    pub active: bool,
    pub nodes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CoreInstall {
    pub engine: String,
    pub channel: String,
    pub version: String,
    pub executable_path: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CoreRelease {
    pub version: String,
    pub asset_name: String,
    pub download_url: String,
    pub published_at: String,
}

/// Latest test data for a single node.
///
/// Latency and Google exit are written independently, so a fresh latency
/// result keeps the previous exit data until the exit probe reports again.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeTestResult {
    pub node_key: String,
    pub latency_ms: Option<u64>,
    /// The last latency test failed. Kept separately from the latency value so
    /// a failure survives an application restart and stays distinguishable
    /// from a node that has never been tested.
    pub latency_failed: bool,
    /// Share of the latency probes that timed out in the last test.
    pub packet_loss: Option<u8>,
    pub exit_ip: Option<String>,
    pub exit_country_code: Option<String>,
    pub exit_country: Option<String>,
    pub exit_region: Option<String>,
    /// IPPure's share of traffic classified as human / bot for the exit.
    pub human_ratio: Option<f64>,
    pub bot_ratio: Option<f64>,
    /// IPPure's risk coefficient for the exit, 0-100.
    pub risk_score: Option<u32>,
    /// Last successful speed test, in MiB/s.
    pub download_mbps: Option<f64>,
    pub upload_mbps: Option<f64>,
}

/// Stored exit columns compared before an identical row is skipped.
type StoredExit = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub struct Database {
    connection: Mutex<Connection>,
}

impl Database {
    pub fn open() -> rusqlite::Result<Self> {
        let database_path = database_path();
        std::fs::create_dir_all(database_path.parent().expect("database path has parent"))
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        let connection = Connection::open(database_path)?;
        // Another instance can briefly hold the write lock while it runs the
        // startup schema checks. Waiting avoids an immediate DatabaseBusy
        // panic in the app when two launches overlap.
        connection.busy_timeout(Duration::from_secs(5))?;
        Self::from_connection(connection)
    }

    fn from_connection(mut connection: Connection) -> rusqlite::Result<Self> {
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS subscriptions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                url TEXT NOT NULL UNIQUE,
                raw_config TEXT NOT NULL DEFAULT '',
                xray_config TEXT NOT NULL DEFAULT '',
                sing_box_config TEXT NOT NULL DEFAULT '',
                auto_update INTEGER NOT NULL DEFAULT 1,
                update_interval TEXT NOT NULL DEFAULT '6h',
                user_agent TEXT NOT NULL DEFAULT '',
                upload TEXT NOT NULL DEFAULT '0 B',
                download TEXT NOT NULL DEFAULT '0 B',
                total TEXT NOT NULL DEFAULT '0 B',
                expire_at INTEGER,
                reset_at INTEGER,
                last_updated TEXT,
                node_count INTEGER NOT NULL DEFAULT 0,
                usable_node_count INTEGER NOT NULL DEFAULT 0,
                selected_node_key TEXT,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS core_installs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                engine TEXT NOT NULL CHECK(engine IN ('xray', 'sing-box', 'mihomo')),
                channel TEXT NOT NULL CHECK(channel IN ('main', 'preview')),
                version TEXT NOT NULL,
                executable_path TEXT NOT NULL,
                installed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                UNIQUE(engine, channel, version)
             );
                 CREATE TABLE IF NOT EXISTS selected_subscription (
                     singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
                     subscription_id INTEGER NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE
                 );
             CREATE TABLE IF NOT EXISTS core_selection (
                singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
                install_id INTEGER NOT NULL REFERENCES core_installs(id)
                 );
                 CREATE TABLE IF NOT EXISTS core_release_cache (
                     engine TEXT NOT NULL,
                     channel TEXT NOT NULL,
                     version TEXT NOT NULL,
                     asset_name TEXT NOT NULL,
                     download_url TEXT NOT NULL,
                     published_at TEXT NOT NULL,
                     cached_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                     PRIMARY KEY (engine, channel, version)
                 );
                 CREATE TABLE IF NOT EXISTS node_test_results (
                     subscription_id INTEGER NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
                     engine TEXT NOT NULL DEFAULT 'xray',
                     node_key TEXT NOT NULL,
                     latency_ms INTEGER,
                     latency_failed INTEGER NOT NULL DEFAULT 0,
                     packet_loss INTEGER,
                     exit_ip TEXT,
                     exit_country_code TEXT,
                     exit_country TEXT,
                     exit_region TEXT,
                     human_ratio REAL,
                     bot_ratio REAL,
                     risk_score INTEGER,
                     download_mbps REAL,
                     upload_mbps REAL,
                     updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                     PRIMARY KEY (subscription_id, engine, node_key)
                 );
                 CREATE TABLE IF NOT EXISTS node_speed_results (
                     subscription_id INTEGER NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
                     engine TEXT NOT NULL,
                     node_key TEXT NOT NULL,
                     provider TEXT NOT NULL,
                     download_mbps REAL,
                     upload_mbps REAL,
                     quality_streaming INTEGER,
                     quality_gaming INTEGER,
                     quality_rtc INTEGER,
                     quality_browsing INTEGER,
                     quality_video_call INTEGER,
                     updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                     PRIMARY KEY (subscription_id, engine, node_key, provider)
                 );
                 CREATE TABLE IF NOT EXISTS app_settings (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS engine_node_selection (
                     subscription_id INTEGER NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
                     engine TEXT NOT NULL,
                     node_key TEXT NOT NULL,
                     PRIMARY KEY (subscription_id, engine)
                 );
                 CREATE TABLE IF NOT EXISTS failover_groups (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     subscription_id INTEGER NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
                     name TEXT NOT NULL,
                     active INTEGER NOT NULL DEFAULT 0,
                     created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                 );
                 CREATE TABLE IF NOT EXISTS failover_group_nodes (
                     group_id INTEGER NOT NULL REFERENCES failover_groups(id) ON DELETE CASCADE,
                     position INTEGER NOT NULL,
                     node_key TEXT NOT NULL,
                     PRIMARY KEY (group_id, position)
                 );
                 CREATE TABLE IF NOT EXISTS failover_state (
                     subscription_id INTEGER PRIMARY KEY REFERENCES subscriptions(id) ON DELETE CASCADE,
                     enabled INTEGER NOT NULL DEFAULT 0
                 );",
        )?;
        // Apply the additive schema changes as one transaction. Checking the
        // column list instead of matching SQLite's English error text keeps a
        // retry after a crash idempotent.
        let migrations = [
            ("subscriptions", "upload", "TEXT NOT NULL DEFAULT '0 B'"),
            ("subscriptions", "download", "TEXT NOT NULL DEFAULT '0 B'"),
            ("subscriptions", "total", "TEXT NOT NULL DEFAULT '0 B'"),
            ("subscriptions", "expire_at", "INTEGER"),
            ("subscriptions", "reset_at", "INTEGER"),
            ("subscriptions", "last_updated", "TEXT"),
            ("subscriptions", "node_count", "INTEGER NOT NULL DEFAULT 0"),
            (
                "subscriptions",
                "usable_node_count",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            ("subscriptions", "selected_node_key", "TEXT"),
            (
                "node_test_results",
                "latency_failed",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            ("node_test_results", "packet_loss", "INTEGER"),
            ("node_test_results", "human_ratio", "REAL"),
            ("node_test_results", "bot_ratio", "REAL"),
            ("node_test_results", "risk_score", "INTEGER"),
            ("node_test_results", "download_mbps", "REAL"),
            ("node_test_results", "upload_mbps", "REAL"),
            ("node_speed_results", "quality_browsing", "INTEGER"),
            ("node_speed_results", "quality_video_call", "INTEGER"),
        ];
        let transaction = connection.transaction()?;
        for (table, column, definition) in migrations {
            if !table_has_column(&transaction, table, column)? {
                transaction.execute(
                    &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                    [],
                )?;
            }
        }
        transaction.commit()?;
        // Older builds only allowed Xray and sing-box in the core_installs
        // CHECK constraint; rebuild the table so mihomo can be installed too.
        migrate_core_installs_engines(&mut connection)?;
        // Results recorded by an older build predate the engine column and can
        // only have come from Xray, which was the only engine it could start.
        migrate_node_test_results_engine(&mut connection)?;
        // Builds before named failover groups kept a single chain per
        // subscription. Move it into a group instead of discarding it.
        migrate_failover_chains(&mut connection)?;
        // Older builds stored one speed per node without naming the site.
        // Attribute those rows to the currently selected site.
        migrate_legacy_speeds(&mut connection)?;
        // Core installs were recorded as absolute paths before the data
        // directory was renamed from `cloak-dx` to `cdx`; point those rows at
        // the copied binaries under the new folder.
        migrate_core_install_paths(&mut connection)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> rusqlite::Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    pub fn add_subscription(
        &self,
        name: &str,
        url: &str,
        auto_update: bool,
        update_interval: &str,
        user_agent: &str,
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO subscriptions (name, url, raw_config, auto_update, update_interval, user_agent)
             VALUES (?1, ?2, '', ?3, ?4, ?5)",
            params![name, url, auto_update, update_interval, user_agent],
        )?;
        let subscription_id = transaction.last_insert_rowid();
        transaction.execute(
            "INSERT OR IGNORE INTO selected_subscription (singleton, subscription_id)
             VALUES (1, ?1)",
            [subscription_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn subscriptions(&self) -> rusqlite::Result<Vec<Subscription>> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let engine = query_selected_engine(&connection)?.unwrap_or_default();
        let mut statement = connection.prepare(
            "SELECT id, name, url, auto_update, update_interval, user_agent, raw_config,
                    upload, download, total, expire_at, reset_at, last_updated,
                          node_count, usable_node_count,
                          COALESCE(engine_node_selection.node_key, subscriptions.selected_node_key),
                          CASE WHEN selected_subscription.subscription_id = subscriptions.id THEN 1 ELSE 0 END
                      FROM subscriptions
                      LEFT JOIN selected_subscription ON selected_subscription.singleton = 1
                      LEFT JOIN engine_node_selection
                          ON engine_node_selection.subscription_id = subscriptions.id
                         AND engine_node_selection.engine = ?1
                      ORDER BY created_at DESC, subscriptions.id DESC",
        )?;
        let rows = statement.query_map(params![engine], |row| {
            Ok(Subscription {
                id: row.get(0)?,
                name: row.get(1)?,
                url: row.get(2)?,
                auto_update: row.get(3)?,
                update_interval: row.get(4)?,
                user_agent: row.get(5)?,
                raw_config: row.get(6)?,
                upload: row.get(7)?,
                download: row.get(8)?,
                total: row.get(9)?,
                expire_at: row.get(10)?,
                reset_at: row.get(11)?,
                last_updated: row.get(12)?,
                node_count: row.get(13)?,
                usable_node_count: row.get(14)?,
                selected_node_key: row.get(15)?,
                selected: row.get(16)?,
            })
        })?;
        rows.collect()
    }

    pub fn selected_subscription(&self) -> rusqlite::Result<Option<Subscription>> {
        Ok(self
            .subscriptions()?
            .into_iter()
            .find(|subscription| subscription.selected))
    }

    /// Engine of the core picked in Settings, or `None` when no core has been
    /// installed yet.
    pub fn selected_engine(&self) -> rusqlite::Result<Option<String>> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        query_selected_engine(&connection)
    }

    pub fn select_subscription(&self, id: i64) -> rusqlite::Result<()> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        connection.execute(
            "INSERT INTO selected_subscription (singleton, subscription_id)
             SELECT 1, id FROM subscriptions WHERE id = ?1
             ON CONFLICT(singleton) DO UPDATE SET subscription_id = excluded.subscription_id",
            [id],
        )?;
        Ok(())
    }

    pub fn select_subscription_node(
        &self,
        subscription_id: i64,
        node_key: &str,
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let engine = query_selected_engine(&connection)?;
        let transaction = connection.transaction()?;
        if let Some(engine) = engine {
            record_engine_node_selection(&transaction, subscription_id, &engine, node_key)?;
        }
        transaction.execute(
            "UPDATE subscriptions SET selected_node_key = ?1 WHERE id = ?2",
            params![node_key, subscription_id],
        )?;
        transaction.commit()
    }

    /// Stores a node under one engine without consulting the current core
    /// selection.
    ///
    /// Used when the user switches cores: the node the old engine was serving
    /// is saved before the new engine becomes active, so switching back can
    /// restore it. Each engine keeps its own row, and a node key is only a
    /// preference (the Proxies page falls back to the first visible node when
    /// a subscription refresh removed it).
    pub fn select_subscription_node_for_engine(
        &self,
        subscription_id: i64,
        engine: &str,
        node_key: &str,
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        record_engine_node_selection(&transaction, subscription_id, engine, node_key)?;
        transaction.execute(
            "UPDATE subscriptions SET selected_node_key = ?1 WHERE id = ?2",
            params![node_key, subscription_id],
        )?;
        transaction.commit()
    }

    pub fn update_subscription(
        &self,
        id: i64,
        name: &str,
        url: &str,
        auto_update: bool,
        update_interval: &str,
        user_agent: &str,
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let previous_url: Option<String> = connection
            .query_row("SELECT url FROM subscriptions WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "UPDATE subscriptions SET name = ?1,
             raw_config = CASE WHEN url <> ?2 THEN '' ELSE raw_config END,
             upload = CASE WHEN url <> ?2 THEN '0 B' ELSE upload END,
             download = CASE WHEN url <> ?2 THEN '0 B' ELSE download END,
             total = CASE WHEN url <> ?2 THEN '0 B' ELSE total END,
             expire_at = CASE WHEN url <> ?2 THEN NULL ELSE expire_at END,
             reset_at = CASE WHEN url <> ?2 THEN NULL ELSE reset_at END,
             last_updated = CASE WHEN url <> ?2 THEN NULL ELSE last_updated END,
             node_count = CASE WHEN url <> ?2 THEN 0 ELSE node_count END,
             usable_node_count = CASE WHEN url <> ?2 THEN 0 ELSE usable_node_count END,
             selected_node_key = CASE WHEN url <> ?2 THEN NULL ELSE selected_node_key END,
             url = ?2, auto_update = ?3, update_interval = ?4, user_agent = ?5
             WHERE id = ?6",
            params![name, url, auto_update, update_interval, user_agent, id],
        )?;
        // Node keys belong to the old subscription content; a new URL makes
        // every per-engine selection meaningless.
        if previous_url.as_deref() != Some(url) {
            for table in ["node_test_results", "node_speed_results"] {
                transaction.execute(
                    &format!("DELETE FROM {table} WHERE subscription_id = ?1"),
                    [id],
                )?;
            }
            transaction.execute(
                "DELETE FROM engine_node_selection WHERE subscription_id = ?1",
                [id],
            )?;
            transaction.execute(
                "DELETE FROM failover_groups WHERE subscription_id = ?1",
                [id],
            )?;
            transaction.execute(
                "DELETE FROM failover_state WHERE subscription_id = ?1",
                [id],
            )?;
        }
        transaction.commit()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_subscription_refresh(
        &self,
        id: i64,
        raw_config: &str,
        upload: Option<&str>,
        download: Option<&str>,
        total: Option<&str>,
        expire_at: Option<i64>,
        reset_at: Option<i64>,
        node_count: u32,
        usable_node_count: u32,
        node_keys: &[String],
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        transaction.execute(
            // A response without a `subscription-userinfo` header leaves
            // the previously stored usage and expiry in place instead of
            // replacing them with zeroes.
            "UPDATE subscriptions SET raw_config = ?1,
             upload = COALESCE(?2, upload),
             download = COALESCE(?3, download),
             total = COALESCE(?4, total),
             expire_at = COALESCE(?5, expire_at),
             reset_at = COALESCE(?6, reset_at),
             node_count = ?7,
             usable_node_count = ?8,
             last_updated = CURRENT_TIMESTAMP WHERE id = ?9",
            params![
                raw_config,
                upload,
                download,
                total,
                expire_at,
                reset_at,
                node_count,
                usable_node_count,
                id
            ],
        )?;
        // Results for nodes the provider removed would otherwise stay in the
        // grid and in the sort order forever.
        if node_keys.is_empty() {
            for table in ["node_test_results", "node_speed_results"] {
                transaction.execute(
                    &format!("DELETE FROM {table} WHERE subscription_id = ?1"),
                    [id],
                )?;
            }
        } else {
            let placeholders = std::iter::repeat_n("?", node_keys.len())
                .collect::<Vec<_>>()
                .join(", ");
            for table in ["node_test_results", "node_speed_results"] {
                let sql = format!(
                    "DELETE FROM {table} WHERE subscription_id = ?1 \
                     AND node_key NOT IN ({placeholders})"
                );
                let mut values: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(node_keys.len() + 1);
                values.push(&id);
                for key in node_keys {
                    values.push(key);
                }
                transaction.execute(&sql, values.as_slice())?;
            }
        }
        transaction.commit()
    }

    /// Removes a subscription and everything stored on its behalf: the fetched
    /// configuration (and therefore every node parsed from it), the cached node
    /// test results and the selection pointing at it.
    ///
    /// The child tables declare `ON DELETE CASCADE`, but deleting explicitly
    /// keeps databases created before that constraint from retaining orphaned
    /// rows, and lets a single transaction cover every table.
    pub fn remove_subscription(&self, id: i64) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM node_test_results WHERE subscription_id = ?1",
            [id],
        )?;
        transaction.execute(
            "DELETE FROM node_speed_results WHERE subscription_id = ?1",
            [id],
        )?;
        transaction.execute(
            "DELETE FROM selected_subscription WHERE subscription_id = ?1",
            [id],
        )?;
        transaction.execute(
            "DELETE FROM engine_node_selection WHERE subscription_id = ?1",
            [id],
        )?;
        transaction.execute("DELETE FROM subscriptions WHERE id = ?1", [id])?;
        transaction.commit()
    }

    pub fn record_core_install(&self, install: &CoreInstall) -> rusqlite::Result<()> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "INSERT INTO core_installs (engine, channel, version, executable_path)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(engine, channel, version) DO UPDATE SET executable_path = excluded.executable_path",
                params![install.engine, install.channel, install.version, install.executable_path],
            )?;
        Ok(())
    }

    pub fn core_installs(&self) -> rusqlite::Result<Vec<CoreInstall>> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let mut statement = connection.prepare(
            "SELECT i.engine, i.channel, i.version, i.executable_path,
                    CASE WHEN s.install_id = i.id THEN 1 ELSE 0 END
             FROM core_installs i LEFT JOIN core_selection s ON s.install_id = i.id
             ORDER BY i.engine, i.channel, i.installed_at DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(CoreInstall {
                engine: row.get(0)?,
                channel: row.get(1)?,
                version: row.get(2)?,
                executable_path: row.get(3)?,
                selected: row.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn select_core(&self, engine: &str, channel: &str, version: &str) -> rusqlite::Result<()> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let install_id: Option<i64> = connection
            .query_row(
                "SELECT id FROM core_installs WHERE engine = ?1 AND channel = ?2 AND version = ?3",
                params![engine, channel, version],
                |row| row.get(0),
            )
            .optional()?;
        let install_id = install_id.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        connection.execute(
            "INSERT INTO core_selection (singleton, install_id) VALUES (1, ?1)
             ON CONFLICT(singleton) DO UPDATE SET install_id = excluded.install_id",
            [install_id],
        )?;
        Ok(())
    }

    pub fn remove_core_install(
        &self,
        engine: &str,
        channel: &str,
        version: &str,
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        let install_id: Option<i64> = transaction
            .query_row(
                "SELECT id FROM core_installs WHERE engine = ?1 AND channel = ?2 AND version = ?3",
                params![engine, channel, version],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(install_id) = install_id {
            transaction.execute(
                "DELETE FROM core_selection WHERE install_id = ?1",
                [install_id],
            )?;
            transaction.execute("DELETE FROM core_installs WHERE id = ?1", [install_id])?;
        }
        transaction.commit()
    }

    pub fn cached_core_releases(
        &self,
        engine: &str,
        channel: &str,
    ) -> rusqlite::Result<Vec<CoreRelease>> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let mut statement = connection.prepare(
            "SELECT version, asset_name, download_url, published_at
             FROM core_release_cache WHERE engine = ?1 AND channel = ?2
             ORDER BY cached_at DESC, rowid ASC",
        )?;
        let rows = statement.query_map(params![engine, channel], |row| {
            Ok(CoreRelease {
                version: row.get(0)?,
                asset_name: row.get(1)?,
                download_url: row.get(2)?,
                published_at: row.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn replace_core_release_cache(
        &self,
        engine: &str,
        channel: &str,
        releases: &[CoreRelease],
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM core_release_cache WHERE engine = ?1 AND channel = ?2",
            params![engine, channel],
        )?;
        {
            let mut statement = transaction.prepare(
                "INSERT INTO core_release_cache
                 (engine, channel, version, asset_name, download_url, published_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for release in releases {
                statement.execute(params![
                    engine,
                    channel,
                    release.version,
                    release.asset_name,
                    release.download_url,
                    release.published_at,
                ])?;
            }
        }
        transaction.commit()
    }

    /// Loads the newest latency and Google exit values a subscription recorded
    /// while running on `engine`.
    pub fn node_test_results(
        &self,
        subscription_id: i64,
        engine: &str,
    ) -> rusqlite::Result<Vec<NodeTestResult>> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let mut statement = connection.prepare(
            "SELECT node_key, latency_ms, latency_failed, packet_loss, exit_ip, exit_country_code,
                    exit_country, exit_region, human_ratio, bot_ratio, risk_score, download_mbps,
                    upload_mbps
             FROM node_test_results WHERE subscription_id = ?1 AND engine = ?2 ORDER BY node_key",
        )?;
        let rows = statement.query_map(params![subscription_id, engine], |row| {
            let latency_ms = row.get::<_, Option<i64>>(1)?.and_then(|value| {
                // Latency is a positive duration; ignore corrupt negative rows.
                u64::try_from(value).ok()
            });
            Ok(NodeTestResult {
                node_key: row.get(0)?,
                latency_ms,
                latency_failed: row.get::<_, i64>(2)? != 0,
                packet_loss: row
                    .get::<_, Option<i64>>(3)?
                    .and_then(|value| u8::try_from(value).ok()),
                exit_ip: row.get(4)?,
                exit_country_code: row.get(5)?,
                exit_country: row.get(6)?,
                exit_region: row.get(7)?,
                human_ratio: row.get(8)?,
                bot_ratio: row.get(9)?,
                risk_score: row
                    .get::<_, Option<i64>>(10)?
                    .and_then(|value| u32::try_from(value).ok()),
                download_mbps: row.get(11)?,
                upload_mbps: row.get(12)?,
            })
        })?;
        rows.collect()
    }

    /// Loads every site's stored speed result for a subscription on one engine.
    ///
    /// Callers filter by `provider`, so Cloudflare and Speedtest.net results
    /// never mix.
    pub fn node_speed_results(
        &self,
        subscription_id: i64,
        engine: &str,
    ) -> rusqlite::Result<Vec<NodeSpeedResult>> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let mut statement = connection.prepare(
            "SELECT node_key, provider, download_mbps, upload_mbps,
                    quality_streaming, quality_gaming, quality_rtc,
                    quality_browsing, quality_video_call
             FROM node_speed_results
             WHERE subscription_id = ?1 AND engine = ?2
             ORDER BY node_key, provider",
        )?;
        let rows = statement.query_map(params![subscription_id, engine], |row| {
            let grade = |index: usize| -> rusqlite::Result<Option<u8>> {
                Ok(row
                    .get::<_, Option<i64>>(index)?
                    .and_then(|value| u8::try_from(value).ok()))
            };
            Ok(NodeSpeedResult {
                node_key: row.get(0)?,
                provider: row.get(1)?,
                download_mbps: row.get(2)?,
                upload_mbps: row.get(3)?,
                quality_streaming: grade(4)?,
                quality_gaming: grade(5)?,
                quality_rtc: grade(6)?,
                quality_browsing: grade(7)?,
                quality_video_call: grade(8)?,
            })
        })?;
        rows.collect()
    }

    /// Stores one node's speed result for a specific test site.
    ///
    /// A row with no measurement at all is removed instead of kept, so the UI
    /// falls back to its default state after a failed run.
    #[allow(clippy::too_many_arguments)]
    pub fn record_node_speed_result(
        &self,
        subscription_id: i64,
        engine: &str,
        node_key: &str,
        provider: &str,
        download_mbps: Option<f64>,
        upload_mbps: Option<f64>,
        quality: Option<SpeedQualityRecord>,
    ) -> rusqlite::Result<()> {
        if download_mbps.is_none() && upload_mbps.is_none() && quality.is_none() {
            return self.clear_node_speed_result(subscription_id, engine, node_key, provider);
        }
        let (streaming, gaming, rtc, browsing, video_call) = match quality {
            Some(SpeedQualityRecord::Cloudflare {
                streaming,
                gaming,
                rtc,
            }) => (Some(streaming), Some(gaming), Some(rtc), None, None),
            Some(SpeedQualityRecord::Speedtest {
                browsing,
                gaming,
                streaming,
                video_call,
            }) => (
                Some(streaming),
                Some(gaming),
                None,
                Some(browsing),
                Some(video_call),
            ),
            None => (None, None, None, None, None),
        };
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "INSERT INTO node_speed_results
                     (subscription_id, engine, node_key, provider, download_mbps, upload_mbps,
                      quality_streaming, quality_gaming, quality_rtc,
                      quality_browsing, quality_video_call)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(subscription_id, engine, node_key, provider) DO UPDATE SET
                     download_mbps = excluded.download_mbps,
                     upload_mbps = excluded.upload_mbps,
                     quality_streaming = excluded.quality_streaming,
                     quality_gaming = excluded.quality_gaming,
                     quality_rtc = excluded.quality_rtc,
                     quality_browsing = excluded.quality_browsing,
                     quality_video_call = excluded.quality_video_call,
                     updated_at = CURRENT_TIMESTAMP",
                params![
                    subscription_id,
                    engine,
                    node_key,
                    provider,
                    download_mbps,
                    upload_mbps,
                    streaming,
                    gaming,
                    rtc,
                    browsing,
                    video_call
                ],
            )?;
        Ok(())
    }

    /// Removes a node's stored result for one test site.
    ///
    /// The other site's row is left untouched, so switching the site select
    /// still shows its own last measurement.
    pub fn clear_node_speed_result(
        &self,
        subscription_id: i64,
        engine: &str,
        node_key: &str,
        provider: &str,
    ) -> rusqlite::Result<()> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "DELETE FROM node_speed_results
                 WHERE subscription_id = ?1 AND engine = ?2 AND node_key = ?3 AND provider = ?4",
                params![subscription_id, engine, node_key, provider],
            )?;
        Ok(())
    }

    /// Replaces the stored latency for a node on one engine. Only the latest
    /// test is kept, and passing `None` marks the last test as failed.
    pub fn record_node_latency(
        &self,
        subscription_id: i64,
        engine: &str,
        node_key: &str,
        latency_ms: Option<u64>,
        packet_loss: Option<u8>,
    ) -> rusqlite::Result<()> {
        let latency_ms = latency_ms.and_then(|value| i64::try_from(value).ok());
        let packet_loss = packet_loss.map(i64::from);
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "INSERT INTO node_test_results
                     (subscription_id, engine, node_key, latency_ms, latency_failed, packet_loss)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(subscription_id, engine, node_key) DO UPDATE SET
                     latency_ms = excluded.latency_ms,
                     latency_failed = excluded.latency_failed,
                     packet_loss = excluded.packet_loss,
                     updated_at = CURRENT_TIMESTAMP",
                params![
                    subscription_id,
                    engine,
                    node_key,
                    latency_ms,
                    i64::from(latency_ms.is_none()),
                    packet_loss
                ],
            )?;
        Ok(())
    }

    /// Replaces the stored Google exit for a node on one engine without
    /// touching its latency. Returns `false` when the exit is unchanged, so a
    /// repeated probe does not rewrite an identical row.
    #[allow(clippy::too_many_arguments)]
    pub fn record_node_google_exit(
        &self,
        subscription_id: i64,
        engine: &str,
        node_key: &str,
        exit_ip: &str,
        country_code: Option<&str>,
        country: Option<&str>,
        region: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let current: Option<StoredExit> = connection
            .query_row(
                "SELECT exit_ip, exit_country_code, exit_country, exit_region
                     FROM node_test_results
                     WHERE subscription_id = ?1 AND engine = ?2 AND node_key = ?3",
                params![subscription_id, engine, node_key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let next = (
            Some(exit_ip.to_string()),
            country_code.map(str::to_string),
            country.map(str::to_string),
            region.map(str::to_string),
        );
        if current.as_ref() == Some(&next) {
            return Ok(false);
        }
        connection.execute(
            "INSERT INTO node_test_results
                     (subscription_id, engine, node_key, exit_ip, exit_country_code, exit_country, exit_region)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(subscription_id, engine, node_key) DO UPDATE SET
                     exit_ip = excluded.exit_ip,
                     exit_country_code = excluded.exit_country_code,
                     exit_country = excluded.exit_country,
                     exit_region = excluded.exit_region,
                     updated_at = CURRENT_TIMESTAMP",
            params![
                subscription_id,
                engine,
                node_key,
                exit_ip,
                country_code,
                country,
                region
            ],
        )?;
        Ok(true)
    }

    /// Replaces the stored IPPure classification for a node without touching
    /// its other measurements. A probe that could not classify the exit clears
    /// the previous values instead of leaving stale data on the card.
    pub fn record_node_ippure(
        &self,
        subscription_id: i64,
        engine: &str,
        node_key: &str,
        human_ratio: Option<f64>,
        bot_ratio: Option<f64>,
        risk_score: Option<u32>,
    ) -> rusqlite::Result<()> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "INSERT INTO node_test_results
                     (subscription_id, engine, node_key, human_ratio, bot_ratio, risk_score)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(subscription_id, engine, node_key) DO UPDATE SET
                     human_ratio = excluded.human_ratio,
                     bot_ratio = excluded.bot_ratio,
                     risk_score = excluded.risk_score,
                     updated_at = CURRENT_TIMESTAMP",
                params![
                    subscription_id,
                    engine,
                    node_key,
                    human_ratio,
                    bot_ratio,
                    risk_score
                ],
            )?;
        Ok(())
    }

    /// Drops every stored test value for the given nodes.
    ///
    /// A new test run starts from a clean slate: the page falls back to the
    /// persisted row whenever its live signal map has no value, so leaving the
    /// row in place would bring the previous latency or exit back as soon as
    /// the signals are cleared.
    #[cfg(test)]
    pub fn clear_node_test_results(
        &self,
        subscription_id: i64,
        engine: &str,
        node_keys: &[String],
    ) -> rusqlite::Result<()> {
        if node_keys.is_empty() {
            return Ok(());
        }
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        {
            let mut statement = transaction.prepare(
                "DELETE FROM node_test_results
                 WHERE subscription_id = ?1 AND engine = ?2 AND node_key = ?3",
            )?;
            for key in node_keys {
                statement.execute(params![subscription_id, engine, key])?;
            }
        }
        transaction.commit()
    }

    /// Drops only the stored Google exit, keeping latency and packet loss.
    ///
    /// An exit test refills the exit but not the latency, so clearing the whole
    /// row would hide a latency result that is still current.
    pub fn clear_node_google_exit(
        &self,
        subscription_id: i64,
        engine: &str,
        node_keys: &[String],
    ) -> rusqlite::Result<()> {
        if node_keys.is_empty() {
            return Ok(());
        }
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        {
            let mut statement = transaction.prepare(
                "UPDATE node_test_results
                 SET exit_ip = NULL, exit_country_code = NULL, exit_country = NULL,
                     exit_region = NULL, updated_at = CURRENT_TIMESTAMP
                 WHERE subscription_id = ?1 AND engine = ?2 AND node_key = ?3",
            )?;
            for key in node_keys {
                statement.execute(params![subscription_id, engine, key])?;
            }
        }
        transaction.commit()
    }

    /// Clears latency and exit values before a latency run, keeping speed and
    /// IPPure data.
    ///
    /// A latency run re-measures latency and the Google exit; a speed test is a
    /// different measurement and must not disappear just because latency is
    /// being retested.
    pub fn clear_node_latency_and_exit(
        &self,
        subscription_id: i64,
        engine: &str,
        node_keys: &[String],
    ) -> rusqlite::Result<()> {
        if node_keys.is_empty() {
            return Ok(());
        }
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        {
            let mut statement = transaction.prepare(
                "UPDATE node_test_results
                 SET latency_ms = NULL, latency_failed = 0, packet_loss = NULL,
                     exit_ip = NULL, exit_country_code = NULL, exit_country = NULL,
                     exit_region = NULL, updated_at = CURRENT_TIMESTAMP
                 WHERE subscription_id = ?1 AND engine = ?2 AND node_key = ?3",
            )?;
            for key in node_keys {
                statement.execute(params![subscription_id, engine, key])?;
            }
        }
        transaction.commit()
    }

    /// Reads a persisted application preference.
    pub fn get_setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()
    }

    /// Stores an application preference, replacing any previous value.
    pub fn set_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
        Ok(())
    }

    /// All named failover groups of a subscription, oldest first.
    pub fn failover_groups(&self, subscription_id: i64) -> rusqlite::Result<Vec<FailoverGroup>> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let groups = {
            let mut statement = connection.prepare(
                "SELECT id, name, active FROM failover_groups
                 WHERE subscription_id = ?1
                 ORDER BY id",
            )?;
            let rows = statement.query_map([subscription_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? != 0,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut node_statement = connection.prepare(
            "SELECT node_key FROM failover_group_nodes
             WHERE group_id = ?1
             ORDER BY position",
        )?;
        let mut result = Vec::with_capacity(groups.len());
        for (id, name, active) in groups {
            let nodes = node_statement
                .query_map([id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            result.push(FailoverGroup {
                id,
                name,
                active,
                nodes,
            });
        }
        Ok(result)
    }

    /// Group the monitor uses for a subscription: the one marked active.
    pub fn active_failover_group(
        &self,
        subscription_id: i64,
    ) -> rusqlite::Result<Option<FailoverGroup>> {
        Ok(self
            .failover_groups(subscription_id)?
            .into_iter()
            .find(|group| group.active))
    }

    /// Creates a named group and returns its id.
    ///
    /// A new group is never active on its own: the user enables it explicitly
    /// with [`Self::set_active_failover_group`], so creating or editing a
    /// chain cannot change what the monitor follows by accident.
    pub fn create_failover_group(&self, subscription_id: i64, name: &str) -> rusqlite::Result<i64> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        connection.execute(
            "INSERT INTO failover_groups (subscription_id, name, active)
             VALUES (?1, ?2, 0)",
            params![subscription_id, name],
        )?;
        Ok(connection.last_insert_rowid())
    }

    pub fn rename_failover_group(&self, group_id: i64, name: &str) -> rusqlite::Result<()> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "UPDATE failover_groups SET name = ?1 WHERE id = ?2",
                params![name, group_id],
            )?;
        Ok(())
    }

    /// Makes `group_id` the group the monitor uses for this subscription.
    ///
    /// Exactly one group stays active; the others keep their chains but are
    /// not consulted.
    pub fn set_active_failover_group(
        &self,
        subscription_id: i64,
        group_id: i64,
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        transaction.execute(
            "UPDATE failover_groups SET active = 0 WHERE subscription_id = ?1",
            [subscription_id],
        )?;
        transaction.execute(
            "UPDATE failover_groups SET active = 1
             WHERE id = ?1 AND subscription_id = ?2",
            params![group_id, subscription_id],
        )?;
        transaction.commit()
    }

    /// Deletes a group and its chain.
    ///
    /// Deleting the active group leaves the subscription without an active
    /// group; the user picks the next one explicitly instead of the app
    /// silently moving the monitor to a chain it was never told about.
    pub fn delete_failover_group(&self, group_id: i64) -> rusqlite::Result<()> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute("DELETE FROM failover_groups WHERE id = ?1", [group_id])?;
        Ok(())
    }

    /// Replaces the chain of one group in one transaction.
    ///
    /// `node_keys` is stored in order, so the caller's first item stays the
    /// primary node. An empty slice leaves the group without a chain.
    pub fn set_failover_group_nodes(
        &self,
        group_id: i64,
        node_keys: &[String],
    ) -> rusqlite::Result<()> {
        let mut connection = self.connection.lock().expect("database mutex poisoned");
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM failover_group_nodes WHERE group_id = ?1",
            [group_id],
        )?;
        {
            let mut statement = transaction.prepare(
                "INSERT INTO failover_group_nodes (group_id, position, node_key)
                 VALUES (?1, ?2, ?3)",
            )?;
            for (position, node_key) in node_keys.iter().enumerate() {
                statement.execute(params![
                    group_id,
                    i64::try_from(position).unwrap_or(i64::MAX),
                    node_key
                ])?;
            }
        }
        transaction.commit()
    }

    /// Whether automatic failover is enabled for a subscription.
    ///
    /// The chain can be prepared while the feature is off; the switch on the
    /// Failover page is what lets the monitor use it.
    pub fn failover_enabled(&self, subscription_id: i64) -> rusqlite::Result<bool> {
        let connection = self.connection.lock().expect("database mutex poisoned");
        let enabled: Option<i64> = connection
            .query_row(
                "SELECT enabled FROM failover_state WHERE subscription_id = ?1",
                [subscription_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(enabled.unwrap_or(0) != 0)
    }

    pub fn set_failover_enabled(
        &self,
        subscription_id: i64,
        enabled: bool,
    ) -> rusqlite::Result<()> {
        self.connection
            .lock()
            .expect("database mutex poisoned")
            .execute(
                "INSERT INTO failover_state (subscription_id, enabled) VALUES (?1, ?2)
                 ON CONFLICT(subscription_id) DO UPDATE SET enabled = excluded.enabled",
                params![subscription_id, i64::from(enabled)],
            )?;
        Ok(())
    }
}

/// Rebuilds `core_installs` so its engine CHECK constraint accepts `mihomo`.
///
/// SQLite cannot change a CHECK constraint in place, so the table is copied
/// into a replacement with the same row ids. `core_selection.install_id`
/// references those ids, so they are preserved and the foreign keys that point
/// at this table survive the rename. Foreign keys are switched off for the
/// rebuild because dropping the old table would otherwise cascade the
/// selection row.
fn migrate_core_installs_engines(connection: &mut Connection) -> rusqlite::Result<()> {
    let table_sql: Option<String> = connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'core_installs'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(table_sql) = table_sql else {
        return Ok(());
    };
    if table_sql.contains("'mihomo'") {
        return Ok(());
    }

    connection.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE core_installs_new (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             engine TEXT NOT NULL CHECK(engine IN ('xray', 'sing-box', 'mihomo')),
             channel TEXT NOT NULL CHECK(channel IN ('main', 'preview')),
             version TEXT NOT NULL,
             executable_path TEXT NOT NULL,
             installed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
             UNIQUE(engine, channel, version)
         );
         INSERT INTO core_installs_new
             (id, engine, channel, version, executable_path, installed_at)
         SELECT id, engine, channel, version, executable_path, installed_at
         FROM core_installs;
         DROP TABLE core_installs;
         ALTER TABLE core_installs_new RENAME TO core_installs;",
    )?;
    transaction.commit()?;
    connection.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(())
}

/// Moves `core_installs.executable_path` rows from the old `cloak-dx` data
/// directory to the current `cdx` directory.
///
/// The binaries were copied to the new folder, but the absolute paths stored by
/// the previous build still pointed at the old location, which made every core
/// launch fail with "executable is missing".
fn migrate_core_install_paths(connection: &mut Connection) -> rusqlite::Result<()> {
    let current = data_directory();
    let Some(parent) = current.parent() else {
        return Ok(());
    };
    let legacy = parent.join("cloak-dx");
    migrate_core_install_paths_from(connection, &legacy, &current)
}

fn migrate_core_install_paths_from(
    connection: &mut Connection,
    legacy_directory: &Path,
    current_directory: &Path,
) -> rusqlite::Result<()> {
    let rows = {
        let mut statement = connection.prepare("SELECT id, executable_path FROM core_installs")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let transaction = connection.transaction()?;
    for (id, executable_path) in rows {
        let Ok(relative) = Path::new(&executable_path).strip_prefix(legacy_directory) else {
            continue;
        };
        let migrated = current_directory.join(relative);
        transaction.execute(
            "UPDATE core_installs SET executable_path = ?1 WHERE id = ?2",
            params![migrated.to_string_lossy(), id],
        )?;
    }
    transaction.commit()
}

/// Rebuilds `node_test_results` so the engine is part of its primary key.
///
/// SQLite cannot change a primary key in place, and an older table has no
/// engine column at all. Every row it holds was produced by Xray because that
/// was the only engine earlier builds could start, so the migration attributes
/// them to `xray` instead of discarding the history.
fn migrate_node_test_results_engine(connection: &mut Connection) -> rusqlite::Result<()> {
    if table_has_column(connection, "node_test_results", "engine")? {
        return Ok(());
    }
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE node_test_results_with_engine (
             subscription_id INTEGER NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
             engine TEXT NOT NULL DEFAULT 'xray',
             node_key TEXT NOT NULL,
             latency_ms INTEGER,
             latency_failed INTEGER NOT NULL DEFAULT 0,
             packet_loss INTEGER,
             exit_ip TEXT,
             exit_country_code TEXT,
             exit_country TEXT,
             exit_region TEXT,
             human_ratio REAL,
             bot_ratio REAL,
             risk_score INTEGER,
             download_mbps REAL,
             upload_mbps REAL,
             updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
             PRIMARY KEY (subscription_id, engine, node_key)
         );
         INSERT INTO node_test_results_with_engine
             (subscription_id, engine, node_key, latency_ms, latency_failed, packet_loss,
              exit_ip, exit_country_code, exit_country, exit_region, human_ratio, bot_ratio,
              risk_score, download_mbps, upload_mbps, updated_at)
         SELECT subscription_id, 'xray', node_key, latency_ms,
                CASE WHEN latency_ms IS NULL THEN 1 ELSE latency_failed END,
                packet_loss, exit_ip, exit_country_code, exit_country, exit_region,
                human_ratio, bot_ratio, risk_score, download_mbps, upload_mbps, updated_at
         FROM node_test_results;
         DROP TABLE node_test_results;
         ALTER TABLE node_test_results_with_engine RENAME TO node_test_results;",
    )?;
    transaction.commit()
}

/// Moves the pre-group failover chain into the first named group.
///
/// Builds before named groups stored one chain per subscription in
/// `failover_chain`; the on/off switch already lived in `failover_state` and
/// stays there. The old table is dropped once its rows have been copied.
fn migrate_failover_chains(connection: &mut Connection) -> rusqlite::Result<()> {
    let has_old_table: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master
                       WHERE type = 'table' AND name = 'failover_chain')",
        [],
        |row| row.get(0),
    )?;
    if !has_old_table {
        return Ok(());
    }

    let transaction = connection.transaction()?;
    let subscriptions = {
        let mut statement =
            transaction.prepare("SELECT DISTINCT subscription_id FROM failover_chain")?;
        let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for subscription_id in subscriptions {
        let has_group: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM failover_groups WHERE subscription_id = ?1)",
            [subscription_id],
            |row| row.get(0),
        )?;
        if has_group {
            continue;
        }
        // The old chain was the only one, so it becomes the active group.
        // The Auto Failover switch keeps living in `failover_state` and is
        // not the same decision as "which group is active".
        transaction.execute(
            "INSERT INTO failover_groups (subscription_id, name, active)
             VALUES (?1, 'Default', 1)",
            [subscription_id],
        )?;
        let group_id = transaction.last_insert_rowid();
        let nodes = {
            let mut statement = transaction.prepare(
                "SELECT node_key FROM failover_chain
                 WHERE subscription_id = ?1
                 ORDER BY position",
            )?;
            let rows = statement.query_map([subscription_id], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        {
            let mut insert = transaction.prepare(
                "INSERT INTO failover_group_nodes (group_id, position, node_key)
                 VALUES (?1, ?2, ?3)",
            )?;
            for (position, node_key) in nodes.iter().enumerate() {
                insert.execute(params![
                    group_id,
                    i64::try_from(position).unwrap_or(i64::MAX),
                    node_key
                ])?;
            }
        }
    }
    transaction.execute("DROP TABLE failover_chain", [])?;
    transaction.commit()
}

/// Copies the old per-node speed columns into the provider-aware table.
///
/// Older builds stored a single speed pair per node without recording which
/// test site produced it. The row is attributed to the currently selected site
/// and only when that node/site pair has no stored result yet, so reopening the
/// database never duplicates or overwrites newer data.
fn migrate_legacy_speeds(connection: &mut Connection) -> rusqlite::Result<()> {
    let transaction = connection.transaction()?;
    let provider = transaction
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'speed_test_provider'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .filter(|value| value == "cloudflare" || value == "speedtest")
        .unwrap_or_else(|| "cloudflare".to_string());
    transaction.execute(
        "INSERT OR IGNORE INTO node_speed_results
             (subscription_id, engine, node_key, provider, download_mbps, upload_mbps)
         SELECT subscription_id, engine, node_key, ?1, download_mbps, upload_mbps
         FROM node_test_results
         WHERE download_mbps IS NOT NULL OR upload_mbps IS NOT NULL",
        params![provider],
    )?;
    // The legacy columns are no longer read. Clearing them makes this migration
    // idempotent: a later start cannot attribute the same data to a newly
    // selected site.
    transaction.execute(
        "UPDATE node_test_results SET download_mbps = NULL, upload_mbps = NULL
         WHERE download_mbps IS NOT NULL OR upload_mbps IS NOT NULL",
        [],
    )?;
    transaction.commit()
}

fn table_has_column(connection: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn data_directory() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("cdx")
}

/// Fixed WebView profile directory inside the app data directory.
///
/// Without an explicit directory WebKit creates a new `cdx-*` profile folder
/// for every launch; pinning it here keeps one stable folder across restarts.
pub fn webview_data_directory() -> PathBuf {
    data_directory().join("webview")
}

fn query_selected_engine(connection: &Connection) -> rusqlite::Result<Option<String>> {
    connection
        .query_row(
            "SELECT i.engine FROM core_selection s
             JOIN core_installs i ON i.id = s.install_id",
            [],
            |row| row.get(0),
        )
        .optional()
}

fn record_engine_node_selection(
    connection: &Connection,
    subscription_id: i64,
    engine: &str,
    node_key: &str,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO engine_node_selection (subscription_id, engine, node_key)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(subscription_id, engine) DO UPDATE SET node_key = excluded.node_key",
        params![subscription_id, engine, node_key],
    )?;
    Ok(())
}

pub fn database_path() -> PathBuf {
    data_directory().join("cdx.sqlite3")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscriptions_are_persisted_and_removable() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription(
                "Example",
                "https://example.com/subscription",
                true,
                "12h",
                "cloak-dx-test",
            )
            .unwrap();

        let subscriptions = database.subscriptions().unwrap();
        assert_eq!(subscriptions.len(), 1);
        assert_eq!(subscriptions[0].name, "Example");
        assert_eq!(subscriptions[0].url, "https://example.com/subscription");
        assert_eq!(subscriptions[0].update_interval, "12h");
        let subscription_id = subscriptions[0].id;
        assert!(subscriptions[0].selected);

        database
            .record_node_latency(
                subscription_id,
                "xray",
                "vless|node-a|host-a",
                Some(120),
                Some(0),
            )
            .unwrap();
        database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "vless|node-a|host-a",
                "203.0.113.7",
                Some("US"),
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            database
                .node_test_results(subscription_id, "xray")
                .unwrap()
                .len(),
            1
        );

        database.remove_subscription(subscription_id).unwrap();
        assert!(database.subscriptions().unwrap().is_empty());
        // Deleting a subscription also erases its node test data and the
        // selection row instead of leaving them behind.
        assert!(database
            .node_test_results(subscription_id, "xray")
            .unwrap()
            .is_empty());
        assert!(database.selected_subscription().unwrap().is_none());
    }

    #[test]
    fn first_subscription_is_selected_and_selection_can_change() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("First", "https://example.com/first", true, "12 hr", "")
            .unwrap();
        let first_id = database.subscriptions().unwrap()[0].id;
        assert_eq!(
            database.selected_subscription().unwrap().unwrap().id,
            first_id
        );

        database
            .add_subscription("Second", "https://example.com/second", true, "12 hr", "")
            .unwrap();
        let subscriptions = database.subscriptions().unwrap();
        let second_id = subscriptions
            .iter()
            .find(|item| item.name == "Second")
            .unwrap()
            .id;
        assert!(
            subscriptions
                .iter()
                .find(|item| item.id == first_id)
                .unwrap()
                .selected
        );
        database.select_subscription(second_id).unwrap();
        assert_eq!(
            database.selected_subscription().unwrap().unwrap().id,
            second_id
        );
    }

    #[test]
    fn selected_node_is_persisted_per_subscription() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("One", "https://example.com/one", true, "12 hr", "")
            .unwrap();
        database
            .add_subscription("Two", "https://example.com/two", true, "12 hr", "")
            .unwrap();
        let subscriptions = database.subscriptions().unwrap();
        let first_id = subscriptions
            .iter()
            .find(|item| item.name == "One")
            .unwrap()
            .id;
        let second_id = subscriptions
            .iter()
            .find(|item| item.name == "Two")
            .unwrap()
            .id;

        database
            .select_subscription_node(first_id, "vless|node-a|host-a")
            .unwrap();
        database
            .select_subscription_node(second_id, "trojan|node-b|host-b")
            .unwrap();

        let subscriptions = database.subscriptions().unwrap();
        assert_eq!(
            subscriptions
                .iter()
                .find(|item| item.id == first_id)
                .unwrap()
                .selected_node_key
                .as_deref(),
            Some("vless|node-a|host-a")
        );
        assert_eq!(
            subscriptions
                .iter()
                .find(|item| item.id == second_id)
                .unwrap()
                .selected_node_key
                .as_deref(),
            Some("trojan|node-b|host-b")
        );
    }

    #[test]
    fn each_engine_remembers_the_node_it_was_running() {
        let database = Database::in_memory().unwrap();
        let xray = CoreInstall {
            engine: "xray".to_string(),
            channel: "main".to_string(),
            version: "v25.1.1".to_string(),
            executable_path: "/tmp/xray/xray".to_string(),
            selected: false,
        };
        let sing_box = CoreInstall {
            engine: "sing-box".to_string(),
            channel: "main".to_string(),
            version: "1.14.3".to_string(),
            executable_path: "/tmp/sing-box/sing-box".to_string(),
            selected: false,
        };
        database.record_core_install(&xray).unwrap();
        database.record_core_install(&sing_box).unwrap();
        database
            .select_core(&xray.engine, &xray.channel, &xray.version)
            .unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12 hr", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;

        let selected_node = |database: &Database| {
            database.subscriptions().unwrap()[0]
                .selected_node_key
                .clone()
        };

        database
            .select_subscription_node(subscription_id, "shared-node")
            .unwrap();
        assert_eq!(selected_node(&database).as_deref(), Some("shared-node"));

        // Switching saves what the old engine was serving and hands the new
        // engine the last node until it has a preference of its own.
        database
            .select_subscription_node_for_engine(subscription_id, "xray", "shared-node")
            .unwrap();
        database
            .select_core(&sing_box.engine, &sing_box.channel, &sing_box.version)
            .unwrap();
        assert_eq!(selected_node(&database).as_deref(), Some("shared-node"));
        database
            .select_subscription_node(subscription_id, "sing-box-only-node")
            .unwrap();
        assert_eq!(
            selected_node(&database).as_deref(),
            Some("sing-box-only-node")
        );

        // Switching back restores the node Xray was serving, and switching
        // again restores sing-box's own node.
        database
            .select_subscription_node_for_engine(subscription_id, "sing-box", "sing-box-only-node")
            .unwrap();
        database
            .select_core(&xray.engine, &xray.channel, &xray.version)
            .unwrap();
        assert_eq!(selected_node(&database).as_deref(), Some("shared-node"));
        database
            .select_subscription_node_for_engine(subscription_id, "xray", "shared-node")
            .unwrap();
        database
            .select_core(&sing_box.engine, &sing_box.channel, &sing_box.version)
            .unwrap();
        assert_eq!(
            selected_node(&database).as_deref(),
            Some("sing-box-only-node")
        );
    }

    #[test]
    fn changing_the_url_forgets_every_engine_selection() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/old", true, "12 hr", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        database
            .select_subscription_node_for_engine(subscription_id, "xray", "node-a")
            .unwrap();
        database
            .select_subscription_node_for_engine(subscription_id, "sing-box", "node-b")
            .unwrap();

        database
            .update_subscription(
                subscription_id,
                "Nodes",
                "https://example.com/new",
                true,
                "12 hr",
                "",
            )
            .unwrap();

        let subscription = database.subscriptions().unwrap().remove(0);
        assert_eq!(subscription.selected_node_key, None);
    }

    #[test]
    fn subscription_refresh_data_survives_metadata_edits_and_clears_on_url_change() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Old name", "https://example.com/old", true, "12 hr", "")
            .unwrap();
        let subscription = database.subscriptions().unwrap().remove(0);
        database
            .update_subscription_refresh(
                subscription.id,
                "raw subscription response",
                Some("1 GB"),
                Some("2 GB"),
                Some("10 GB"),
                Some(1_800_000_000),
                Some(1_700_000_000),
                7,
                7,
                &[],
            )
            .unwrap();

        database
            .update_subscription(
                subscription.id,
                "New name",
                &subscription.url,
                true,
                "24 hr",
                "",
            )
            .unwrap();
        let updated = database.subscriptions().unwrap().remove(0);
        assert_eq!(updated.name, "New name");
        assert_eq!(updated.raw_config, "raw subscription response");
        assert_eq!(updated.upload, "1 GB");
        assert_eq!(updated.node_count, 7);
        assert_eq!(updated.usable_node_count, 7);

        database
            .update_subscription(
                subscription.id,
                "New name",
                "https://example.com/new",
                true,
                "24 hr",
                "",
            )
            .unwrap();
        let changed_url = database.subscriptions().unwrap().remove(0);
        assert!(changed_url.raw_config.is_empty());
        assert_eq!(changed_url.upload, "0 B");
        assert_eq!(changed_url.expire_at, None);
        assert_eq!(changed_url.node_count, 0);
        assert_eq!(changed_url.usable_node_count, 0);
    }

    #[test]
    fn installed_core_selection_is_persisted() {
        let database = Database::in_memory().unwrap();
        let core = CoreInstall {
            engine: "sing-box".to_string(),
            channel: "preview".to_string(),
            version: "1.11.0-rc.1".to_string(),
            executable_path: "/tmp/sing-box".to_string(),
            selected: false,
        };
        database.record_core_install(&core).unwrap();
        database
            .select_core(&core.engine, &core.channel, &core.version)
            .unwrap();

        let installed = database.core_installs().unwrap();
        assert_eq!(installed.len(), 1);
        assert!(installed[0].selected);
        assert_eq!(installed[0].executable_path, "/tmp/sing-box");
    }

    #[test]
    fn removing_core_install_clears_its_selection() {
        let database = Database::in_memory().unwrap();
        let xray = CoreInstall {
            engine: "xray".to_string(),
            channel: "main".to_string(),
            version: "v25.1.1".to_string(),
            executable_path: "/tmp/xray/xray".to_string(),
            selected: false,
        };
        let sing_box = CoreInstall {
            engine: "sing-box".to_string(),
            channel: "main".to_string(),
            version: "1.14.3".to_string(),
            executable_path: "/tmp/sing-box/sing-box".to_string(),
            selected: false,
        };
        database.record_core_install(&xray).unwrap();
        database.record_core_install(&sing_box).unwrap();
        database
            .select_core(&xray.engine, &xray.channel, &xray.version)
            .unwrap();

        database
            .remove_core_install(&xray.engine, &xray.channel, &xray.version)
            .unwrap();

        let installed = database.core_installs().unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].engine, "sing-box");
        assert!(!installed[0].selected);
        database
            .select_core(&sing_box.engine, &sing_box.channel, &sing_box.version)
            .unwrap();
        assert!(database.core_installs().unwrap()[0].selected);
    }

    #[test]
    fn node_results_are_kept_separately_per_engine() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        database
            .record_node_latency(subscription_id, "xray", "node-a", Some(120), Some(0))
            .unwrap();
        database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "node-a",
                "203.0.113.7",
                Some("US"),
                None,
                None,
            )
            .unwrap();
        database
            .record_node_latency(subscription_id, "sing-box", "node-a", Some(45), Some(0))
            .unwrap();

        let xray = database.node_test_results(subscription_id, "xray").unwrap();
        assert_eq!(xray.len(), 1);
        assert_eq!(xray[0].latency_ms, Some(120));
        assert_eq!(xray[0].exit_ip.as_deref(), Some("203.0.113.7"));

        // The same node keeps a different result under the other engine; the
        // Xray values are not overwritten or reused.
        let sing_box = database
            .node_test_results(subscription_id, "sing-box")
            .unwrap();
        assert_eq!(sing_box.len(), 1);
        assert_eq!(sing_box[0].latency_ms, Some(45));
        assert_eq!(sing_box[0].exit_ip, None);
    }

    #[test]
    fn ippure_ratios_persist_without_touching_other_measurements() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        database
            .record_node_latency(subscription_id, "xray", "node-a", Some(120), Some(0))
            .unwrap();
        database
            .record_node_ippure(
                subscription_id,
                "xray",
                "node-a",
                Some(95.5),
                Some(4.5),
                Some(12),
            )
            .unwrap();

        let row = &database.node_test_results(subscription_id, "xray").unwrap()[0];
        assert_eq!(row.latency_ms, Some(120));
        assert_eq!(row.human_ratio, Some(95.5));
        assert_eq!(row.bot_ratio, Some(4.5));
        assert_eq!(row.risk_score, Some(12));

        // A probe without a classification clears the ratios but keeps the
        // latency measured by the same run.
        database
            .record_node_ippure(subscription_id, "xray", "node-a", None, None, None)
            .unwrap();
        let row = &database.node_test_results(subscription_id, "xray").unwrap()[0];
        assert_eq!(row.latency_ms, Some(120));
        assert_eq!(row.human_ratio, None);
        assert_eq!(row.bot_ratio, None);
        assert_eq!(row.risk_score, None);

        // A speed test on a node that never ran the latency probe creates a
        // row without a latency; that is not a latency failure.
        database
            .record_node_ippure(
                subscription_id,
                "xray",
                "node-b",
                Some(60.0),
                Some(40.0),
                Some(31),
            )
            .unwrap();
        let rows = database.node_test_results(subscription_id, "xray").unwrap();
        let only_ippure = rows.iter().find(|row| row.node_key == "node-b").unwrap();
        assert_eq!(only_ippure.latency_ms, None);
        assert!(!only_ippure.latency_failed);
        assert_eq!(only_ippure.human_ratio, Some(60.0));
        assert_eq!(only_ippure.risk_score, Some(31));
    }

    #[test]
    fn speed_results_are_stored_separately_per_provider() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;

        database
            .record_node_speed_result(
                subscription_id,
                "xray",
                "node-a",
                "cloudflare",
                Some(12.5),
                Some(3.5),
                Some(SpeedQualityRecord::Cloudflare {
                    streaming: 4,
                    gaming: 3,
                    rtc: 2,
                }),
            )
            .unwrap();
        database
            .record_node_speed_result(
                subscription_id,
                "xray",
                "node-a",
                "speedtest",
                Some(30.0),
                Some(5.0),
                Some(SpeedQualityRecord::Speedtest {
                    browsing: 3,
                    gaming: 2,
                    streaming: 4,
                    video_call: 1,
                }),
            )
            .unwrap();

        let rows = database
            .node_speed_results(subscription_id, "xray")
            .unwrap();
        assert_eq!(rows.len(), 2);
        let cloudflare = rows
            .iter()
            .find(|row| row.provider == "cloudflare")
            .unwrap();
        assert_eq!(cloudflare.download_mbps, Some(12.5));
        assert_eq!(cloudflare.upload_mbps, Some(3.5));
        assert_eq!(cloudflare.cloudflare_quality(), Some((4, 3, 2)));
        assert_eq!(cloudflare.speedtest_quality(), None);
        let speedtest = rows.iter().find(|row| row.provider == "speedtest").unwrap();
        assert_eq!(speedtest.download_mbps, Some(30.0));
        assert_eq!(speedtest.upload_mbps, Some(5.0));
        assert_eq!(speedtest.cloudflare_quality(), None);
        assert_eq!(speedtest.speedtest_quality(), Some((3, 2, 4, 1)));

        // Clearing one site leaves the other site's result in place.
        database
            .clear_node_speed_result(subscription_id, "xray", "node-a", "speedtest")
            .unwrap();
        let rows = database
            .node_speed_results(subscription_id, "xray")
            .unwrap();
        assert!(rows.iter().any(|row| row.provider == "cloudflare"));
        assert!(!rows.iter().any(|row| row.provider == "speedtest"));
    }

    #[test]
    fn google_exit_writes_are_skipped_when_nothing_changed() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;

        assert!(database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "node-a",
                "203.0.113.7",
                Some("US"),
                Some("United States"),
                Some("Los Angeles"),
            )
            .unwrap());
        assert!(!database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "node-a",
                "203.0.113.7",
                Some("US"),
                Some("United States"),
                Some("Los Angeles"),
            )
            .unwrap());
        assert!(database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "node-a",
                "203.0.113.8",
                Some("US"),
                Some("United States"),
                Some("Los Angeles"),
            )
            .unwrap());
    }

    #[test]
    fn results_from_before_the_engine_column_are_attributed_to_xray() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE subscriptions (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL,
                     url TEXT NOT NULL UNIQUE,
                     raw_config TEXT NOT NULL DEFAULT '',
                     xray_config TEXT NOT NULL DEFAULT '',
                     sing_box_config TEXT NOT NULL DEFAULT '',
                     auto_update INTEGER NOT NULL DEFAULT 1,
                     update_interval TEXT NOT NULL DEFAULT '12h',
                     user_agent TEXT NOT NULL DEFAULT '',
                     upload TEXT NOT NULL DEFAULT '0 B',
                     download TEXT NOT NULL DEFAULT '0 B',
                     total TEXT NOT NULL DEFAULT '0 B',
                     expire_at INTEGER,
                     reset_at INTEGER,
                     last_updated TEXT,
                     node_count INTEGER NOT NULL DEFAULT 0,
                     usable_node_count INTEGER NOT NULL DEFAULT 0,
                     selected_node_key TEXT,
                     created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                 );
                 INSERT INTO subscriptions (id, name, url)
                 VALUES (1, 'Legacy', 'https://example.com/legacy');
                 CREATE TABLE node_test_results (
                     subscription_id INTEGER NOT NULL,
                     node_key TEXT NOT NULL,
                     latency_ms INTEGER,
                     latency_failed INTEGER NOT NULL DEFAULT 0,
                     packet_loss INTEGER,
                     exit_ip TEXT,
                     exit_country_code TEXT,
                     exit_country TEXT,
                     exit_region TEXT,
                     updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                     PRIMARY KEY (subscription_id, node_key)
                 );
                 INSERT INTO node_test_results (subscription_id, node_key, latency_ms)
                 VALUES (1, 'node-a', 42);",
            )
            .unwrap();

        let database = Database::from_connection(connection).unwrap();
        let xray = database.node_test_results(1, "xray").unwrap();
        assert_eq!(xray.len(), 1);
        assert_eq!(xray[0].latency_ms, Some(42));
        assert!(database
            .node_test_results(1, "sing-box")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn adding_a_mihomo_install_works_on_a_database_from_an_older_build() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE core_installs (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     engine TEXT NOT NULL CHECK(engine IN ('xray', 'sing-box')),
                     channel TEXT NOT NULL CHECK(channel IN ('main', 'preview')),
                     version TEXT NOT NULL,
                     executable_path TEXT NOT NULL,
                     installed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                     UNIQUE(engine, channel, version)
                 );
                 INSERT INTO core_installs (engine, channel, version, executable_path)
                 VALUES ('xray', 'main', 'v25.1.1', '/tmp/xray/xray');",
            )
            .unwrap();

        let database = Database::from_connection(connection).unwrap();
        let mihomo = CoreInstall {
            engine: "mihomo".to_string(),
            channel: "main".to_string(),
            version: "v1.19.0".to_string(),
            executable_path: "/tmp/mihomo/mihomo".to_string(),
            selected: false,
        };
        database.record_core_install(&mihomo).unwrap();
        database
            .select_core(&mihomo.engine, &mihomo.channel, &mihomo.version)
            .unwrap();

        let installed = database.core_installs().unwrap();
        assert_eq!(installed.len(), 2);
        assert!(installed
            .iter()
            .any(|install| install.engine == "mihomo" && install.selected));
        assert!(installed.iter().any(|install| install.engine == "xray"));
    }

    #[test]
    fn selected_engine_names_the_core_picked_in_settings() {
        let database = Database::in_memory().unwrap();
        assert_eq!(database.selected_engine().unwrap(), None);

        let xray = CoreInstall {
            engine: "xray".to_string(),
            channel: "main".to_string(),
            version: "v25.1.1".to_string(),
            executable_path: "/tmp/xray/xray".to_string(),
            selected: false,
        };
        let sing_box = CoreInstall {
            engine: "sing-box".to_string(),
            channel: "main".to_string(),
            version: "1.14.3".to_string(),
            executable_path: "/tmp/sing-box/sing-box".to_string(),
            selected: false,
        };
        database.record_core_install(&xray).unwrap();
        database.record_core_install(&sing_box).unwrap();
        database
            .select_core(&xray.engine, &xray.channel, &xray.version)
            .unwrap();
        assert_eq!(database.selected_engine().unwrap().as_deref(), Some("xray"));
        database
            .select_core(&sing_box.engine, &sing_box.channel, &sing_box.version)
            .unwrap();
        assert_eq!(
            database.selected_engine().unwrap().as_deref(),
            Some("sing-box")
        );
    }

    #[test]
    fn persistent_database_path_is_absolute() {
        assert!(database_path().is_absolute());
    }

    #[test]
    fn app_directories_use_the_fixed_cdx_folder() {
        assert_eq!(
            data_directory().file_name().and_then(|name| name.to_str()),
            Some("cdx")
        );
        assert!(database_path().ends_with("cdx/cdx.sqlite3"));
        assert!(webview_data_directory().ends_with("cdx/webview"));
    }

    #[test]
    fn core_install_paths_follow_the_cdx_data_directory() {
        let database = Database::in_memory().unwrap();
        database
            .record_core_install(&CoreInstall {
                engine: "mihomo".to_string(),
                channel: "main".to_string(),
                version: "v1.19.35".to_string(),
                executable_path:
                    "/home/user/.local/share/cloak-dx/cores/mihomo/main/v1.19.35/mihomo"
                        .to_string(),
                selected: false,
            })
            .unwrap();
        {
            let mut connection = database.connection.lock().unwrap();
            migrate_core_install_paths_from(
                &mut connection,
                Path::new("/home/user/.local/share/cloak-dx"),
                Path::new("/home/user/.local/share/cdx"),
            )
            .unwrap();
        }
        let installs = database.core_installs().unwrap();
        assert_eq!(
            installs[0].executable_path,
            "/home/user/.local/share/cdx/cores/mihomo/main/v1.19.35/mihomo"
        );
    }

    #[test]
    fn release_versions_are_persisted_per_engine_and_channel() {
        let database = Database::in_memory().unwrap();
        let releases = vec![CoreRelease {
            version: "1.14.3".to_string(),
            asset_name: "sing-box-1.14.3-linux-amd64.tar.gz".to_string(),
            download_url: "https://example.com/sing-box.tar.gz".to_string(),
            published_at: "2026-10-22".to_string(),
        }];
        database
            .replace_core_release_cache("sing-box", "main", &releases)
            .unwrap();

        assert_eq!(
            database.cached_core_releases("sing-box", "main").unwrap(),
            releases
        );
        assert!(database
            .cached_core_releases("xray", "main")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn node_results_keep_only_the_latest_values() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;

        database
            .record_node_latency(subscription_id, "xray", "node-a", Some(120), Some(0))
            .unwrap();
        database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "node-a",
                "203.0.113.7",
                Some("US"),
                Some("United States"),
                Some("California"),
            )
            .unwrap();

        // A newer latency replaces the old one without touching the exit data.
        database
            .record_node_latency(subscription_id, "xray", "node-a", Some(85), Some(25))
            .unwrap();
        let results = database.node_test_results(subscription_id, "xray").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].latency_ms, Some(85));
        assert!(!results[0].latency_failed);
        assert_eq!(results[0].packet_loss, Some(25));
        assert_eq!(results[0].exit_ip.as_deref(), Some("203.0.113.7"));
        assert_eq!(results[0].exit_country_code.as_deref(), Some("US"));

        // A newer exit replaces the old one without touching the latency.
        database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "node-a",
                "198.51.100.9",
                Some("JP"),
                Some("Japan"),
                Some("Tokyo"),
            )
            .unwrap();
        let results = database.node_test_results(subscription_id, "xray").unwrap();
        assert_eq!(results[0].latency_ms, Some(85));
        assert_eq!(results[0].exit_ip.as_deref(), Some("198.51.100.9"));
        assert_eq!(results[0].exit_country_code.as_deref(), Some("JP"));
        assert_eq!(results[0].exit_region.as_deref(), Some("Tokyo"));
    }

    #[test]
    fn a_new_test_run_clears_the_previous_values_it_replaces() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        for key in ["node-a", "node-b"] {
            database
                .record_node_latency(subscription_id, "xray", key, Some(120), Some(0))
                .unwrap();
            database
                .record_node_google_exit(
                    subscription_id,
                    "xray",
                    key,
                    "203.0.113.7",
                    Some("US"),
                    Some("United States"),
                    Some("California"),
                )
                .unwrap();
        }

        // An exit-only retest forgets the exit but keeps the latency it does
        // not retest.
        database
            .clear_node_google_exit(subscription_id, "xray", &["node-a".to_string()])
            .unwrap();
        let results = database.node_test_results(subscription_id, "xray").unwrap();
        let node_a = results
            .iter()
            .find(|result| result.node_key == "node-a")
            .unwrap();
        assert_eq!(node_a.latency_ms, Some(120));
        assert_eq!(node_a.exit_ip, None);
        assert_eq!(node_a.exit_country_code, None);

        // A latency run refills the exit as well, so its whole row goes away.
        database
            .clear_node_test_results(subscription_id, "xray", &["node-b".to_string()])
            .unwrap();
        let results = database.node_test_results(subscription_id, "xray").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].node_key, "node-a");
    }

    #[test]
    fn application_settings_are_persisted_and_updated() {
        let database = Database::in_memory().unwrap();
        assert_eq!(database.get_setting("hide_timeout").unwrap(), None);

        database.set_setting("hide_timeout", "1").unwrap();
        assert_eq!(
            database.get_setting("hide_timeout").unwrap().as_deref(),
            Some("1")
        );

        database.set_setting("hide_timeout", "0").unwrap();
        assert_eq!(
            database.get_setting("hide_timeout").unwrap().as_deref(),
            Some("0")
        );
    }

    #[test]
    fn failed_latency_clears_the_stored_latency_but_keeps_the_exit() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Nodes", "https://example.com/nodes", true, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        database
            .record_node_latency(subscription_id, "xray", "node-a", Some(42), Some(0))
            .unwrap();
        database
            .record_node_google_exit(
                subscription_id,
                "xray",
                "node-a",
                "203.0.113.7",
                Some("US"),
                None,
                None,
            )
            .unwrap();

        database
            .record_node_latency(subscription_id, "xray", "node-a", None, None)
            .unwrap();

        let results = database.node_test_results(subscription_id, "xray").unwrap();
        assert_eq!(results[0].latency_ms, None);
        assert!(results[0].latency_failed);
        assert_eq!(results[0].packet_loss, None);
        assert_eq!(results[0].exit_ip.as_deref(), Some("203.0.113.7"));

        // A later success clears the persisted failure marker.
        database
            .record_node_latency(subscription_id, "xray", "node-a", Some(30), Some(0))
            .unwrap();
        let results = database.node_test_results(subscription_id, "xray").unwrap();
        assert_eq!(results[0].latency_ms, Some(30));
        assert!(!results[0].latency_failed);
        assert_eq!(results[0].packet_loss, Some(0));
    }

    #[test]
    fn failover_groups_keep_their_chains_in_order_and_replace_atomically() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Example", "https://example.com/sub", false, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        assert!(database
            .failover_groups(subscription_id)
            .unwrap()
            .is_empty());

        let group_id = database
            .create_failover_group(subscription_id, "Main")
            .unwrap();
        let groups = database.failover_groups(subscription_id).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, group_id);
        assert_eq!(groups[0].name, "Main");
        // Creating a group never activates it; that is an explicit action.
        assert!(!groups[0].active);
        assert!(groups[0].nodes.is_empty());

        database
            .set_failover_group_nodes(
                group_id,
                &[
                    "primary".to_string(),
                    "backup-1".to_string(),
                    "backup-2".to_string(),
                ],
            )
            .unwrap();
        assert_eq!(
            database.failover_groups(subscription_id).unwrap()[0].nodes,
            ["primary", "backup-1", "backup-2"]
        );

        // Saving a shorter chain must not leave the old tail behind.
        database
            .set_failover_group_nodes(group_id, &["primary".to_string()])
            .unwrap();
        assert_eq!(
            database.failover_groups(subscription_id).unwrap()[0].nodes,
            ["primary"]
        );

        database.set_failover_group_nodes(group_id, &[]).unwrap();
        assert!(database.failover_groups(subscription_id).unwrap()[0]
            .nodes
            .is_empty());
    }

    #[test]
    fn multiple_failover_groups_keep_separate_chains_and_activate_explicitly() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Example", "https://example.com/sub", false, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;

        let main = database
            .create_failover_group(subscription_id, "Main")
            .unwrap();
        let spare = database
            .create_failover_group(subscription_id, "Spare")
            .unwrap();
        database
            .set_failover_group_nodes(main, &["a".to_string(), "b".to_string()])
            .unwrap();
        database
            .set_failover_group_nodes(spare, &["c".to_string(), "d".to_string()])
            .unwrap();
        database.rename_failover_group(spare, "Weekend").unwrap();

        let groups = database.failover_groups(subscription_id).unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].nodes, ["a", "b"]);
        assert_eq!(groups[1].name, "Weekend");
        assert_eq!(groups[1].nodes, ["c", "d"]);
        // Creating groups leaves every one of them inactive.
        assert_eq!(groups.iter().filter(|group| group.active).count(), 0);
        assert!(database
            .active_failover_group(subscription_id)
            .unwrap()
            .is_none());

        // Activating a group must not disturb either chain.
        database
            .set_active_failover_group(subscription_id, spare)
            .unwrap();
        assert_eq!(
            database
                .active_failover_group(subscription_id)
                .unwrap()
                .unwrap()
                .id,
            spare
        );
        assert_eq!(
            database.failover_groups(subscription_id).unwrap()[0].nodes,
            ["a", "b"]
        );

        // Deleting the active group leaves no group active; the user picks
        // the next one explicitly.
        database.delete_failover_group(spare).unwrap();
        let groups = database.failover_groups(subscription_id).unwrap();
        assert_eq!(groups.len(), 1);
        assert!(!groups[0].active);
        assert_eq!(groups[0].id, main);
    }

    #[test]
    fn failover_switch_is_stored_and_reset_with_a_new_url() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Example", "https://example.com/sub", false, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        assert!(!database.failover_enabled(subscription_id).unwrap());

        database
            .set_failover_enabled(subscription_id, true)
            .unwrap();
        assert!(database.failover_enabled(subscription_id).unwrap());
        database
            .set_failover_enabled(subscription_id, false)
            .unwrap();
        assert!(!database.failover_enabled(subscription_id).unwrap());

        database
            .set_failover_enabled(subscription_id, true)
            .unwrap();
        database
            .update_subscription(
                subscription_id,
                "Example",
                "https://example.com/other",
                false,
                "12h",
                "",
            )
            .unwrap();
        assert!(!database.failover_enabled(subscription_id).unwrap());
    }

    #[test]
    fn changing_a_subscription_url_clears_its_failover_groups() {
        let database = Database::in_memory().unwrap();
        database
            .add_subscription("Example", "https://example.com/sub", false, "12h", "")
            .unwrap();
        let subscription_id = database.subscriptions().unwrap()[0].id;
        let group_id = database
            .create_failover_group(subscription_id, "Main")
            .unwrap();
        database
            .set_failover_group_nodes(group_id, &["primary".to_string(), "backup".to_string()])
            .unwrap();

        database
            .update_subscription(
                subscription_id,
                "Example",
                "https://example.com/other",
                false,
                "12h",
                "",
            )
            .unwrap();
        assert!(database
            .failover_groups(subscription_id)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn an_old_single_chain_is_migrated_into_a_named_group() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE subscriptions (id INTEGER PRIMARY KEY);
                 CREATE TABLE failover_chain (
                     subscription_id INTEGER NOT NULL,
                     position INTEGER NOT NULL,
                     node_key TEXT NOT NULL,
                     PRIMARY KEY (subscription_id, position)
                 );
                 CREATE TABLE failover_state (
                     subscription_id INTEGER PRIMARY KEY,
                     enabled INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE failover_groups (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     subscription_id INTEGER NOT NULL,
                     name TEXT NOT NULL,
                     active INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE failover_group_nodes (
                     group_id INTEGER NOT NULL,
                     position INTEGER NOT NULL,
                     node_key TEXT NOT NULL,
                     PRIMARY KEY (group_id, position)
                 );
                 INSERT INTO subscriptions (id) VALUES (1);
                 INSERT INTO failover_chain VALUES (1, 0, 'primary'), (1, 1, 'backup');
                 INSERT INTO failover_state VALUES (1, 0);",
            )
            .unwrap();

        migrate_failover_chains(&mut connection).unwrap();

        let (name, active): (String, i64) = connection
            .query_row("SELECT name, active FROM failover_groups", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(name, "Default");
        assert_eq!(active, 1);
        let mut statement = connection
            .prepare("SELECT node_key FROM failover_group_nodes ORDER BY position")
            .unwrap();
        let nodes: Vec<String> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(nodes, ["primary", "backup"]);
        // The old table is gone once its rows were copied.
        let old_table: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'failover_chain'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(old_table, 0);
    }
}
