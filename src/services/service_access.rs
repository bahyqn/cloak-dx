//! Checks whether the active node can reach common services.
//!
//! Every request goes through the core's SOCKS inbound with `socks5h`, so the
//! node resolves the hostname and the answer describes what a browser on the
//! far side of the tunnel would see.

use std::time::{Duration, Instant};

use super::proxy_test::proxied_client;

const SERVICE_TIMEOUT: Duration = Duration::from_secs(15);
const GOOGLE_PING_URL: &str = "https://www.gstatic.com/generate_204";

/// Categories used to group the service picker tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceCategory {
    All,
    Ai,
    Streaming,
    Social,
    Developer,
    Gaming,
    Other,
}

impl ServiceCategory {
    pub const ALL: [ServiceCategory; 7] = [
        ServiceCategory::All,
        ServiceCategory::Ai,
        ServiceCategory::Streaming,
        ServiceCategory::Social,
        ServiceCategory::Developer,
        ServiceCategory::Gaming,
        ServiceCategory::Other,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ServiceCategory::All => "all",
            ServiceCategory::Ai => "ai",
            ServiceCategory::Streaming => "streaming",
            ServiceCategory::Social => "social",
            ServiceCategory::Developer => "developer",
            ServiceCategory::Gaming => "gaming",
            ServiceCategory::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ServiceCategory::All => "All",
            ServiceCategory::Ai => "AI",
            ServiceCategory::Streaming => "Streaming",
            ServiceCategory::Social => "Social",
            ServiceCategory::Developer => "Developer",
            ServiceCategory::Gaming => "Gaming",
            ServiceCategory::Other => "Other",
        }
    }

    pub fn matches(self, service: ServiceId) -> bool {
        self == ServiceCategory::All || service.category() == self
    }
}

/// Services the user can watch from the dashboard and the Network page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServiceId {
    // AI
    Gemini,
    ChatGpt,
    Claude,
    Grok,
    // Streaming
    YouTube,
    YouTubeMusic,
    Netflix,
    PrimeVideo,
    DisneyPlus,
    Spotify,
    // Social
    Reddit,
    X,
    Discord,
    Telegram,
    StackOverflow,
    // Developer
    Google,
    GitHub,
    Wikipedia,
    GitLab,
    Npm,
    Pip,
    Uv,
    // Gaming
    Steam,
    EpicGames,
    // Other
    PayPal,
}

impl ServiceId {
    pub const ALL: [ServiceId; 25] = [
        ServiceId::Gemini,
        ServiceId::ChatGpt,
        ServiceId::Claude,
        ServiceId::Grok,
        ServiceId::YouTube,
        ServiceId::YouTubeMusic,
        ServiceId::Netflix,
        ServiceId::PrimeVideo,
        ServiceId::DisneyPlus,
        ServiceId::Spotify,
        ServiceId::Reddit,
        ServiceId::X,
        ServiceId::Discord,
        ServiceId::Telegram,
        ServiceId::StackOverflow,
        ServiceId::Google,
        ServiceId::GitHub,
        ServiceId::Wikipedia,
        ServiceId::GitLab,
        ServiceId::Npm,
        ServiceId::Pip,
        ServiceId::Uv,
        ServiceId::Steam,
        ServiceId::EpicGames,
        ServiceId::PayPal,
    ];
    /// How many services the picker lets the user watch at once.
    pub const SELECTED_LIMIT: usize = 4;

    pub fn id(self) -> &'static str {
        match self {
            ServiceId::Gemini => "gemini",
            ServiceId::ChatGpt => "chatgpt",
            ServiceId::Claude => "claude",
            ServiceId::Grok => "grok",
            ServiceId::YouTube => "youtube",
            ServiceId::YouTubeMusic => "youtube_music",
            ServiceId::Netflix => "netflix",
            ServiceId::PrimeVideo => "prime_video",
            ServiceId::DisneyPlus => "disneyplus",
            ServiceId::Spotify => "spotify",
            ServiceId::Reddit => "reddit",
            ServiceId::X => "x",
            ServiceId::Discord => "discord",
            ServiceId::Telegram => "telegram",
            ServiceId::StackOverflow => "stackoverflow",
            ServiceId::GitHub => "github",
            ServiceId::Wikipedia => "wikipedia",
            ServiceId::GitLab => "gitlab",
            ServiceId::Npm => "npm",
            ServiceId::Pip => "pip",
            ServiceId::Uv => "uv",
            ServiceId::Steam => "steam",
            ServiceId::EpicGames => "epicgames",
            ServiceId::Google => "google",
            ServiceId::PayPal => "paypal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ServiceId::Gemini => "Gemini",
            ServiceId::ChatGpt => "ChatGPT",
            ServiceId::Claude => "Claude",
            ServiceId::Grok => "Grok",
            ServiceId::YouTube => "YouTube",
            ServiceId::YouTubeMusic => "YouTube Music",
            ServiceId::Netflix => "Netflix",
            ServiceId::PrimeVideo => "Prime Video",
            ServiceId::DisneyPlus => "Disney+",
            ServiceId::Spotify => "Spotify",
            ServiceId::Reddit => "Reddit",
            ServiceId::X => "X",
            ServiceId::Discord => "Discord",
            ServiceId::Telegram => "Telegram",
            ServiceId::StackOverflow => "Stack Overflow",
            ServiceId::GitHub => "GitHub",
            ServiceId::Wikipedia => "Wikipedia",
            ServiceId::GitLab => "GitLab",
            ServiceId::Npm => "npm",
            ServiceId::Pip => "pip",
            ServiceId::Uv => "uv",
            ServiceId::Steam => "Steam",
            ServiceId::EpicGames => "Epic Games",
            ServiceId::Google => "Google",
            ServiceId::PayPal => "PayPal",
        }
    }

    pub fn category(self) -> ServiceCategory {
        match self {
            ServiceId::Gemini | ServiceId::ChatGpt | ServiceId::Claude | ServiceId::Grok => {
                ServiceCategory::Ai
            }
            ServiceId::YouTube
            | ServiceId::YouTubeMusic
            | ServiceId::Netflix
            | ServiceId::PrimeVideo
            | ServiceId::DisneyPlus
            | ServiceId::Spotify => ServiceCategory::Streaming,
            ServiceId::Reddit
            | ServiceId::X
            | ServiceId::Discord
            | ServiceId::Telegram
            | ServiceId::StackOverflow => ServiceCategory::Social,
            ServiceId::Google
            | ServiceId::GitHub
            | ServiceId::Wikipedia
            | ServiceId::GitLab
            | ServiceId::Npm
            | ServiceId::Pip
            | ServiceId::Uv => ServiceCategory::Developer,
            ServiceId::Steam | ServiceId::EpicGames => ServiceCategory::Gaming,
            ServiceId::PayPal => ServiceCategory::Other,
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|service| service.id() == value)
    }

    /// Endpoint used to decide whether the service answers through the node.
    fn url(self) -> &'static str {
        match self {
            ServiceId::Gemini => "https://gemini.google.com/",
            ServiceId::ChatGpt => "https://chatgpt.com/",
            ServiceId::Claude => "https://claude.ai/",
            ServiceId::Grok => "https://grok.com/",
            ServiceId::YouTube => "https://www.youtube.com/",
            ServiceId::YouTubeMusic => "https://music.youtube.com/",
            ServiceId::Netflix => "https://www.netflix.com/",
            ServiceId::PrimeVideo => "https://www.primevideo.com/",
            ServiceId::DisneyPlus => "https://www.disneyplus.com/",
            ServiceId::Spotify => "https://open.spotify.com/",
            ServiceId::Reddit => "https://www.reddit.com/",
            ServiceId::X => "https://x.com/",
            ServiceId::Discord => "https://discord.com/",
            ServiceId::Telegram => "https://web.telegram.org/",
            ServiceId::StackOverflow => "https://stackoverflow.com/",
            ServiceId::GitHub => "https://github.com/",
            ServiceId::Wikipedia => "https://www.wikipedia.org/",
            ServiceId::GitLab => "https://gitlab.com/",
            ServiceId::Npm => "https://www.npmjs.com/",
            ServiceId::Pip => "https://pypi.org/",
            ServiceId::Uv => "https://docs.astral.sh/uv/",
            ServiceId::Steam => "https://store.steampowered.com/",
            ServiceId::EpicGames => "https://store.epicgames.com/",
            ServiceId::Google => "https://www.google.com/generate_204",
            ServiceId::PayPal => "https://www.paypal.com/",
        }
    }

    /// Services shown before the user changes the selection.
    pub fn default_selection() -> Vec<Self> {
        vec![ServiceId::Google, ServiceId::YouTube, ServiceId::Netflix]
    }

    /// Commas are enough here: ids are ASCII and never contain one.
    pub fn serialize(selection: &[Self]) -> String {
        selection
            .iter()
            .map(|service| service.id())
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn parse_selection(value: &str) -> Vec<Self> {
        let mut selection = Vec::new();
        for part in value.split(',') {
            let Some(service) = Self::from_id(part.trim()) else {
                continue;
            };
            if selection.contains(&service) {
                continue;
            }
            selection.push(service);
            if selection.len() == Self::SELECTED_LIMIT {
                break;
            }
        }
        selection
    }

    /// Adds or removes one service, keeping the selection within
    /// [`Self::SELECTED_LIMIT`]. Existing entries keep their order and the
    /// service being added goes to the end, so the rows stay stable while the
    /// user works through the picker.
    pub fn set_selected(selection: &[Self], service: Self, selected: bool) -> Vec<Self> {
        let mut next = selection
            .iter()
            .copied()
            .filter(|existing| *existing != service)
            .collect::<Vec<_>>();
        if selected && next.len() < Self::SELECTED_LIMIT {
            next.push(service);
        }
        next
    }
}

/// Result of reaching one service through the active node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceCheck {
    pub latency_ms: u64,
    pub status: u16,
}

/// Requests the service through the node. Any successful HTTP response means
/// the node can reach it; redirects are followed by the client first.
pub async fn test_service(socks_port: u16, service: ServiceId) -> Result<ServiceCheck, String> {
    let client = proxied_client(socks_port, SERVICE_TIMEOUT)?;
    let started = Instant::now();
    let response = client
        .get(service.url())
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = response.status();
    if status.is_success() {
        Ok(ServiceCheck {
            latency_ms,
            status: status.as_u16(),
        })
    } else {
        Err(format!("HTTP {status}"))
    }
}

/// Round-trip to Google's 204 endpoint, used for the dashboard's Google Ping
/// row. It runs alongside the service checks so the row works even when Google
/// is not one of the watched services.
pub async fn test_google_ping(socks_port: u16) -> Result<u64, String> {
    let client = proxied_client(socks_port, SERVICE_TIMEOUT)?;
    let started = Instant::now();
    let response = client
        .get(GOOGLE_PING_URL)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if status.is_success() {
        Ok(started.elapsed().as_millis() as u64)
    } else {
        Err(format!("HTTP {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::ServiceId;

    #[test]
    fn service_ids_round_trip() {
        for service in ServiceId::ALL {
            assert_eq!(ServiceId::from_id(service.id()), Some(service));
        }
        assert_eq!(ServiceId::from_id("unknown"), None);
    }

    #[test]
    fn every_service_belongs_to_one_category_tab() {
        use super::ServiceCategory;

        for service in ServiceId::ALL {
            let category = service.category();
            assert_ne!(category, ServiceCategory::All);
            assert!(category.matches(service));
            assert!(ServiceCategory::All.matches(service));
        }
        for category in ServiceCategory::ALL {
            if category != ServiceCategory::All {
                assert!(
                    ServiceId::ALL
                        .iter()
                        .any(|service| category.matches(*service)),
                    "{category:?} tab must list at least one service"
                );
            }
        }
    }

    #[test]
    fn selection_serialization_skips_duplicates_and_extra_entries() {
        let selection = vec![ServiceId::Google, ServiceId::GitHub, ServiceId::Netflix];
        let encoded = ServiceId::serialize(&selection);
        assert_eq!(encoded, "google,github,netflix");
        assert_eq!(ServiceId::parse_selection(&encoded), selection);

        assert_eq!(
            ServiceId::parse_selection("google,google,youtube,netflix,github"),
            vec![
                ServiceId::Google,
                ServiceId::YouTube,
                ServiceId::Netflix,
                ServiceId::GitHub
            ]
        );
        assert!(ServiceId::parse_selection("").is_empty());
    }

    #[test]
    fn selecting_and_clearing_services_keeps_the_order_and_the_limit() {
        let initial = vec![ServiceId::Google, ServiceId::YouTube, ServiceId::Netflix];

        // Checking a service appends it without duplicating an existing entry.
        assert_eq!(
            ServiceId::set_selected(&initial, ServiceId::GitHub, true),
            vec![
                ServiceId::Google,
                ServiceId::YouTube,
                ServiceId::Netflix,
                ServiceId::GitHub
            ]
        );
        // Unchecking removes just that service.
        assert_eq!(
            ServiceId::set_selected(&initial, ServiceId::YouTube, false),
            vec![ServiceId::Google, ServiceId::Netflix]
        );
        // Re-checking an entry that is already selected is a no-op.
        assert_eq!(
            ServiceId::set_selected(&initial, ServiceId::Netflix, true),
            initial
        );
    }

    #[test]
    fn the_picker_never_holds_more_than_four_services() {
        let full = vec![
            ServiceId::Google,
            ServiceId::YouTube,
            ServiceId::Netflix,
            ServiceId::GitHub,
        ];

        assert_eq!(
            ServiceId::set_selected(&full, ServiceId::Telegram, true),
            full
        );
        // A fifth selection is accepted only after one is unchecked.
        let freed = ServiceId::set_selected(&full, ServiceId::YouTube, false);
        assert_eq!(
            ServiceId::set_selected(&freed, ServiceId::Telegram, true),
            vec![
                ServiceId::Google,
                ServiceId::Netflix,
                ServiceId::GitHub,
                ServiceId::Telegram
            ]
        );
    }
}
