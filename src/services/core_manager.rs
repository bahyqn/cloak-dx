use std::{fs, io::Cursor, path::PathBuf, time::Duration};

use flate2::read::GzDecoder;
use reqwest::header::{ACCEPT, USER_AGENT};
use serde_json::Value;
use tar::Archive;
use zip::ZipArchive;

pub use super::database::CoreRelease;
use super::database::{data_directory, CoreInstall, Database};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Engine {
    Xray,
    SingBox,
    Mihomo,
}

impl Engine {
    pub fn id(self) -> &'static str {
        match self {
            Self::Xray => "xray",
            Self::SingBox => "sing-box",
            Self::Mihomo => "mihomo",
        }
    }

    pub fn repository(self) -> &'static str {
        match self {
            Self::Xray => "XTLS/Xray-core",
            Self::SingBox => "SagerNet/sing-box",
            Self::Mihomo => "MetaCubeX/mihomo",
        }
    }

    fn binary_name(self) -> &'static str {
        match self {
            Self::Xray => "xray",
            Self::SingBox => "sing-box",
            Self::Mihomo => "mihomo",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Channel {
    Main,
    Preview,
}

impl Channel {
    pub fn id(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Preview => "preview",
        }
    }
}

pub async fn available_releases(
    engine: Engine,
    channel: Channel,
) -> Result<Vec<CoreRelease>, String> {
    let client = reqwest::Client::builder()
        .user_agent("cloak-dx")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let endpoint = format!(
        "https://api.github.com/repos/{}/releases?per_page=10",
        engine.repository()
    );
    let response = client
        .get(endpoint)
        .header(USER_AGENT, "cloak-dx")
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await;
    let Ok(response) = response else {
        return available_releases_from_atom(&client, engine, channel).await;
    };
    if !response.status().is_success() {
        return available_releases_from_atom(&client, engine, channel).await;
    }
    let payload: Value = match response.json().await {
        Ok(payload) => payload,
        Err(_) => return available_releases_from_atom(&client, engine, channel).await,
    };
    let Some(releases) = payload.as_array() else {
        return Err("GitHub returned an invalid release list".to_string());
    };
    let mut available = Vec::new();
    for release in releases {
        let is_preview = release["prerelease"].as_bool().unwrap_or(false);
        if (channel == Channel::Preview) != is_preview || release["draft"].as_bool() == Some(true) {
            continue;
        }
        let Ok(asset) = find_asset(release, engine) else {
            continue;
        };
        let (Some(version), Some(asset_name), Some(download_url)) = (
            release["tag_name"].as_str(),
            asset["name"].as_str(),
            asset["browser_download_url"].as_str(),
        ) else {
            continue;
        };
        available.push(CoreRelease {
            version: version.to_string(),
            asset_name: asset_name.to_string(),
            download_url: download_url.to_string(),
            published_at: release["published_at"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        });
    }
    ensure_default_release(engine, channel, &mut available);
    Ok(available)
}

async fn available_releases_from_atom(
    client: &reqwest::Client,
    engine: Engine,
    channel: Channel,
) -> Result<Vec<CoreRelease>, String> {
    let url = format!("https://github.com/{}/releases.atom", engine.repository());
    let xml = client
        .get(url)
        .header(USER_AGENT, "cloak-dx")
        .send()
        .await
        .map_err(|error| format!("Release API unavailable and Atom fallback failed: {error}"))?
        .error_for_status()
        .map_err(|error| format!("Release API unavailable and Atom fallback failed: {error}"))?
        .text()
        .await
        .map_err(|error| error.to_string())?;
    let mut releases = parse_atom_releases(&xml, engine, channel)?;
    ensure_default_release(engine, channel, &mut releases);
    Ok(releases)
}

fn parse_atom_releases(
    xml: &str,
    engine: Engine,
    channel: Channel,
) -> Result<Vec<CoreRelease>, String> {
    let document = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
    let mut releases = Vec::new();
    for entry in document
        .descendants()
        .filter(|node| node.has_tag_name("entry"))
    {
        let Some(title) = entry
            .children()
            .find(|node| node.has_tag_name("title"))
            .and_then(|node| node.text())
        else {
            continue;
        };
        let title = title.trim();
        // The Atom `<title>` is the release *name* (for Xray: `Xray-core
        // v26.12.22`), while the download URL needs the release *tag*
        // (`v26.12.22`). Reading the tag from the entry link keeps the fallback
        // working when the GitHub API is unavailable.
        let tag = atom_release_tag(entry).unwrap_or_else(|| title.to_string());
        if is_preview_tag(&tag) != (channel == Channel::Preview) {
            continue;
        }
        let published_at = entry
            .children()
            .find(|node| node.has_tag_name("updated"))
            .and_then(|node| node.text())
            .unwrap_or_default()
            .to_string();
        let (asset_name, download_url) = release_asset(engine, &tag);
        releases.push(CoreRelease {
            version: tag,
            asset_name,
            download_url,
            published_at,
        });
    }
    Ok(releases)
}

/// Release tag carried by an Atom entry's `/releases/tag/<tag>` link.
///
/// Falls back to the trailing component of the entry id, which is also the
/// tag, when the feed omits the link.
fn atom_release_tag(entry: roxmltree::Node<'_, '_>) -> Option<String> {
    let from_link = entry
        .children()
        .filter(|node| node.has_tag_name("link"))
        .filter_map(|node| node.attribute("href"))
        .find_map(|href| href.rsplit_once("/tag/").map(|(_, tag)| tag.trim()))
        .filter(|tag| !tag.is_empty());
    if let Some(tag) = from_link {
        return Some(tag.to_string());
    }
    entry
        .children()
        .find(|node| node.has_tag_name("id"))
        .and_then(|node| node.text())
        .map(str::trim)
        .and_then(|id| id.rsplit('/').next())
        .filter(|tag| !tag.is_empty())
        .map(str::to_string)
}

fn is_preview_tag(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    ["alpha", "beta", "rc", "preview", "dev"]
        .iter()
        .any(|marker| lower.contains(marker))
}

fn release_asset(engine: Engine, version: &str) -> (String, String) {
    let tag = version.trim_start_matches('v');
    let version_tag = if version.starts_with('v') {
        version.to_string()
    } else {
        format!("v{version}")
    };
    let release_tag = match engine {
        Engine::SingBox | Engine::Mihomo if !version.starts_with('v') => format!("v{version}"),
        _ => version.to_string(),
    };
    let name = match (engine, cfg!(target_arch = "aarch64")) {
        (Engine::Xray, true) => "Xray-linux-arm64-v8a.zip".to_string(),
        (Engine::Xray, false) => "Xray-linux-64.zip".to_string(),
        (Engine::SingBox, true) => format!("sing-box-{tag}-linux-arm64.tar.gz"),
        (Engine::SingBox, false) => format!("sing-box-{tag}-linux-amd64.tar.gz"),
        // Mihomo publishes one gzip-compressed executable per platform whose
        // name embeds the version tag, e.g. `mihomo-linux-amd64-v1.19.0.gz`.
        (Engine::Mihomo, true) => format!("mihomo-linux-arm64-{version_tag}.gz"),
        (Engine::Mihomo, false) => format!("mihomo-linux-amd64-{version_tag}.gz"),
    };
    let url = format!(
        "https://github.com/{}/releases/download/{release_tag}/{name}",
        engine.repository()
    );
    (name, url)
}

/// Last known-good stable release for each engine, pinned in the app.
///
/// These are the versions the app is verified against; keeping them in the
/// release list lets users roll back when a future upstream release cannot
/// start or drops a config option the app still generates.
const DEFAULT_XRAY_VERSION: &str = "v26.12.22";
const DEFAULT_SING_BOX_VERSION: &str = "v1.14.10";
const DEFAULT_MIHOMO_VERSION: &str = "v1.19.35";

pub fn default_release(engine: Engine, channel: Channel) -> Option<CoreRelease> {
    if channel != Channel::Main {
        return None;
    }
    let version = match engine {
        Engine::Xray => DEFAULT_XRAY_VERSION,
        Engine::SingBox => DEFAULT_SING_BOX_VERSION,
        Engine::Mihomo => DEFAULT_MIHOMO_VERSION,
    };
    let (asset_name, download_url) = release_asset(engine, version);
    Some(CoreRelease {
        version: version.to_string(),
        asset_name,
        download_url,
        published_at: String::new(),
    })
}

pub fn with_default_release(
    engine: Engine,
    channel: Channel,
    mut releases: Vec<CoreRelease>,
) -> Vec<CoreRelease> {
    ensure_default_release(engine, channel, &mut releases);
    releases
}

fn ensure_default_release(engine: Engine, channel: Channel, releases: &mut Vec<CoreRelease>) {
    let Some(default) = default_release(engine, channel) else {
        return;
    };
    releases.retain(|release| release.version != default.version);
    releases.insert(0, default);
}

pub async fn install_release(
    database: &Database,
    engine: Engine,
    channel: Channel,
    release: &CoreRelease,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<CoreInstall, String> {
    // A release archive is tens of MiB. A connect/read timeout keeps a stalled
    // GitHub connection from hanging the install task forever, and the cap
    // stops an oversized response from exhausting memory.
    const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
    let client = reqwest::Client::builder()
        .user_agent("cloak-dx")
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(&release.download_url)
        .header(USER_AGENT, "cloak-dx")
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    let total_bytes = response.content_length();
    if total_bytes.is_some_and(|total| total > MAX_ARCHIVE_BYTES) {
        return Err("The core archive is larger than the supported size.".to_string());
    }
    let mut archive_bytes = Vec::new();
    let mut downloaded_bytes = 0_u64;
    on_progress(downloaded_bytes, total_bytes);
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        downloaded_bytes += chunk.len() as u64;
        if downloaded_bytes > MAX_ARCHIVE_BYTES {
            return Err("The core archive is larger than the supported size.".to_string());
        }
        archive_bytes.extend_from_slice(&chunk);
        on_progress(downloaded_bytes, total_bytes);
    }

    let destination = core_directory(engine, channel, &release.version);
    fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
    let executable_path = destination.join(engine.binary_name());
    // Extract to a temporary path first so a failed copy never leaves a
    // truncated executable that looks installed.
    let temporary_path = destination.join(format!(".{}.partial", engine.binary_name()));
    if let Err(error) =
        extract_executable(engine, &release.asset_name, &archive_bytes, &temporary_path)
    {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }
    if let Err(error) = set_executable(&temporary_path) {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary_path, &executable_path) {
        let _ = fs::remove_file(&temporary_path);
        return Err(error.to_string());
    }

    let install = CoreInstall {
        engine: engine.id().to_owned(),
        channel: channel.id().to_owned(),
        version: release.version.clone(),
        executable_path: executable_path.to_string_lossy().into_owned(),
        selected: false,
    };
    database
        .record_core_install(&install)
        .map_err(|error| error.to_string())?;
    Ok(install)
}

pub fn remove_install(database: &Database, install: &CoreInstall) -> Result<(), String> {
    // Delete the files first: if the directory cannot be removed, the database
    // row must stay so the UI can offer the removal again. Deleting the row
    // first would orphan files the user can no longer see.
    let executable_path = PathBuf::from(&install.executable_path);
    // Revoke the TUN capabilities along with the core. Files managed by the
    // app are deleted below anyway, but an executable outside the managed
    // storage directory (or one the deletion cannot reach) must not keep its
    // authorization after the install row is gone.
    super::proxy_core::revoke_tun_capabilities(&executable_path)?;
    if let Some(directory) = executable_path.parent() {
        let storage = core_storage_directory();
        if directory.starts_with(&storage) && directory != storage {
            if let Err(error) = fs::remove_dir_all(directory) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!("The core files could not be deleted: {error}"));
                }
            }
        }
    }

    database
        .remove_core_install(&install.engine, &install.channel, &install.version)
        .map_err(|error| error.to_string())
}

fn find_asset(release: &Value, engine: Engine) -> Result<Value, String> {
    let architecture_matches = |name: &str| match (engine, cfg!(target_arch = "aarch64")) {
        (Engine::Xray, true) => name.contains("linux-arm64-v8a"),
        (Engine::Xray, false) => name.contains("linux-64"),
        (Engine::SingBox, true) => name.contains("linux-arm64"),
        (Engine::SingBox, false) => name.contains("linux-amd64"),
        (Engine::Mihomo, true) => name.contains("linux-arm64"),
        (Engine::Mihomo, false) => name.contains("linux-amd64"),
    };
    release["assets"]
        .as_array()
        .and_then(|assets| {
            assets.iter().find(|asset| {
                let name = asset["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                architecture_matches(&name)
                    && match engine {
                        Engine::Xray => name.starts_with("xray-linux-") && name.ends_with(".zip"),
                        Engine::SingBox => {
                            name.starts_with("sing-box-")
                                && name.ends_with(".tar.gz")
                                && !name.contains("-musl")
                                && !name.contains("-glibc")
                        }
                        Engine::Mihomo => {
                            name.starts_with("mihomo-linux-")
                                && name.ends_with(".gz")
                                && !name.ends_with(".tar.gz")
                                && !name.contains("compatible")
                                && !name.contains("-go1")
                        }
                    }
            })
        })
        .cloned()
        .ok_or_else(|| {
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x86_64"
            };
            format!("No Linux {arch} release archive found for {}", engine.id())
        })
}

fn extract_executable(
    engine: Engine,
    archive_name: &str,
    bytes: &[u8],
    output: &PathBuf,
) -> Result<(), String> {
    let target = engine.binary_name();
    if archive_name.ends_with(".zip") {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|error| error.to_string())?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
            let entry_name = entry.name().map_err(|error| error.to_string())?;
            if PathBuf::from(&*entry_name)
                .file_name()
                .and_then(|name| name.to_str())
                == Some(target)
            {
                let mut file = fs::File::create(output).map_err(|error| error.to_string())?;
                std::io::copy(&mut entry, &mut file).map_err(|error| error.to_string())?;
                return Ok(());
            }
        }
    } else if archive_name.ends_with(".tar.gz") || archive_name.ends_with(".tgz") {
        let decoder = GzDecoder::new(Cursor::new(bytes));
        let mut archive = Archive::new(decoder);
        let entries = archive.entries().map_err(|error| error.to_string())?;
        for entry in entries {
            let mut entry = entry.map_err(|error| error.to_string())?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            if entry
                .path()
                .map_err(|error| error.to_string())?
                .file_name()
                .and_then(|name| name.to_str())
                == Some(target)
            {
                let mut file = fs::File::create(output).map_err(|error| error.to_string())?;
                std::io::copy(&mut entry, &mut file).map_err(|error| error.to_string())?;
                return Ok(());
            }
        }
    } else if archive_name.ends_with(".gz") {
        // mihomo ships a single gzip-compressed executable rather than an
        // archive folder.
        let mut decoder = GzDecoder::new(Cursor::new(bytes));
        let mut file = fs::File::create(output).map_err(|error| error.to_string())?;
        std::io::copy(&mut decoder, &mut file).map_err(|error| error.to_string())?;
        return Ok(());
    }
    Err(format!(
        "Executable {target} was not found in release archive"
    ))
}

fn set_executable(path: &PathBuf) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn core_directory(engine: Engine, channel: Channel, version: &str) -> PathBuf {
    data_directory()
        .join("cores")
        .join(engine.id())
        .join(channel.id())
        .join(version.replace(['/', '\\'], "_"))
}

pub fn core_storage_directory() -> PathBuf {
    data_directory().join("cores")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_current_linux_release_asset_names() {
        let xray_release = serde_json::json!({
            "assets": [
                {"name": "Xray-linux-64.zip", "browser_download_url": "https://example.com/xray.zip"},
                {"name": "Xray-linux-64.zip.dgst", "browser_download_url": "https://example.com/xray.dgst"}
            ]
        });
        assert_eq!(
            find_asset(&xray_release, Engine::Xray).unwrap()["name"],
            "Xray-linux-64.zip"
        );

        let sing_box_release = serde_json::json!({
            "assets": [
                {"name": "sing-box-1.14.3-linux-amd64-musl.tar.gz", "browser_download_url": "https://example.com/musl.tar.gz"},
                {"name": "sing-box-1.14.3-linux-amd64.tar.gz", "browser_download_url": "https://example.com/sing-box.tar.gz"}
            ]
        });
        assert_eq!(
            find_asset(&sing_box_release, Engine::SingBox).unwrap()["name"],
            "sing-box-1.14.3-linux-amd64.tar.gz"
        );

        let mihomo_release = serde_json::json!({
            "assets": [
                {"name": "mihomo-linux-amd64-compatible-v1.19.0.gz", "browser_download_url": "https://example.com/compatible.gz"},
                {"name": "mihomo-linux-amd64-v1.19.0.gz", "browser_download_url": "https://example.com/mihomo.gz"}
            ]
        });
        assert_eq!(
            find_asset(&mihomo_release, Engine::Mihomo).unwrap()["name"],
            "mihomo-linux-amd64-v1.19.0.gz"
        );
    }

    #[test]
    fn mihomo_release_assets_use_their_gzip_name() {
        let (name, url) = release_asset(Engine::Mihomo, "v1.19.0");
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        };
        assert_eq!(name, format!("mihomo-linux-{arch}-v1.19.0.gz"));
        assert_eq!(
            url,
            format!(
                "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.0/mihomo-linux-{arch}-v1.19.0.gz"
            )
        );
    }

    #[test]
    fn atom_titles_use_the_release_tag_in_the_download_url() {
        // GitHub's feed names Xray releases `Xray-core v26.12.22`; only the tag
        // from the entry link resolves to a real download.
        let feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry>
                <title>Xray-core v26.12.22</title>
                <link rel="alternate" type="text/html" href="https://github.com/XTLS/Xray-core/releases/tag/v26.12.22"/>
                <id>tag:github.com,2008:Repository/123456/v26.12.22</id>
                <updated>2026-11-09T07:17:13Z</updated>
            </entry>
        </feed>"#;
        let releases = parse_atom_releases(feed, Engine::Xray, Channel::Main).unwrap();
        assert_eq!(releases[0].version, "v26.12.22");
        assert!(releases[0]
            .download_url
            .contains("/releases/download/v26.12.22/Xray-linux-"));
        assert!(releases[0].download_url.ends_with(".zip"));
    }

    #[test]
    fn parses_atom_tags_into_stable_and_preview_releases() {
        let feed = r#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry><title>v1.14.3</title><updated>2026-01-01T00:00:00Z</updated></entry>
            <entry><title>v1.15.0-alpha.12</title><updated>2026-02-01T00:00:00Z</updated></entry>
        </feed>"#;
        let stable = parse_atom_releases(feed, Engine::SingBox, Channel::Main).unwrap();
        let preview = parse_atom_releases(feed, Engine::SingBox, Channel::Preview).unwrap();
        assert_eq!(stable[0].version, "v1.14.3");
        assert_eq!(stable[0].asset_name, "sing-box-1.14.3-linux-amd64.tar.gz");
        assert_eq!(
            stable[0].download_url,
            "https://github.com/SagerNet/sing-box/releases/download/v1.14.3/sing-box-1.14.3-linux-amd64.tar.gz"
        );
        assert_eq!(preview[0].version, "v1.15.0-alpha.12");
    }

    #[test]
    fn built_in_defaults_pin_the_supported_releases() {
        let xray = default_release(Engine::Xray, Channel::Main).unwrap();
        let sing_box = default_release(Engine::SingBox, Channel::Main).unwrap();
        let mihomo = default_release(Engine::Mihomo, Channel::Main).unwrap();
        let (xray_asset, sing_box_asset, mihomo_asset) = if cfg!(target_arch = "aarch64") {
            (
                "Xray-linux-arm64-v8a.zip",
                "sing-box-1.14.10-linux-arm64.tar.gz",
                "mihomo-linux-arm64-v1.19.35.gz",
            )
        } else {
            (
                "Xray-linux-64.zip",
                "sing-box-1.14.10-linux-amd64.tar.gz",
                "mihomo-linux-amd64-v1.19.35.gz",
            )
        };

        assert_eq!(xray.version, "v26.12.22");
        assert_eq!(xray.asset_name, xray_asset);
        assert_eq!(
            xray.download_url,
            format!("https://github.com/XTLS/Xray-core/releases/download/v26.12.22/{xray_asset}")
        );
        assert_eq!(sing_box.version, "v1.14.10");
        assert_eq!(sing_box.asset_name, sing_box_asset);
        assert_eq!(
            sing_box.download_url,
            format!(
                "https://github.com/SagerNet/sing-box/releases/download/v1.14.10/{sing_box_asset}"
            )
        );
        assert_eq!(mihomo.version, "v1.19.35");
        assert_eq!(mihomo.asset_name, mihomo_asset);
        assert_eq!(
            mihomo.download_url,
            format!(
                "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.35/{mihomo_asset}"
            )
        );
        assert!(default_release(Engine::Xray, Channel::Preview).is_none());
    }

    #[test]
    fn default_release_stays_first_without_duplicating() {
        let newer = CoreRelease {
            version: "v99.0.0".to_string(),
            asset_name: "newer.zip".to_string(),
            download_url: "https://example.com/newer.zip".to_string(),
            published_at: "2027-01-01T00:00:00Z".to_string(),
        };
        let default = default_release(Engine::Xray, Channel::Main).unwrap();
        let merged =
            with_default_release(Engine::Xray, Channel::Main, vec![newer.clone(), default]);

        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].version, "v26.12.22");
        assert_eq!(
            merged[0].download_url,
            default_release(Engine::Xray, Channel::Main)
                .unwrap()
                .download_url
        );
        assert_eq!(merged[1].version, "v99.0.0");

        let preview = with_default_release(Engine::Xray, Channel::Preview, vec![newer]);
        assert_eq!(preview.len(), 1);
        assert_eq!(preview[0].version, "v99.0.0");
    }
}
