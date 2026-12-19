//! Synology Photos URL detection, metadata parsing, and (under `oembed`) API client.
//!
//! Supports two kinds of links:
//! - **Public share links** (`https://<host>[/photo]/mo/sharing/<passphrase>`):
//!   fetched anonymously; the share page's `og:image` (a relative URL such as
//!   `<passphrase>/cover.jpg`) resolves to a directly fetchable JPEG thumbnail.
//! - **Private links** (`https://<host>[/photo]/#/personal_space/.../item/<id>`,
//!   `#/shared_space/...`, `#/album/...`): resolved using `SYNO.API.Auth` +
//!   `SYNO.Foto[Team].Browse.Item` + `SYNO.Foto[Team].Thumbnail` with credentials
//!   stored outside the notes repo (`~/.config/patto/credentials.toml` or env vars).

use url::Url;

use crate::utils::extract_og_meta;

/// Which Synology Photos library space a URL targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SynologySpace {
    Personal,
    Shared,
    Unknown,
}

/// Parsed Synology Photos URL.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SynologyPhotosTarget {
    PublicShare {
        /// Share URL without fragment.
        share_url: String,
        /// Base URL for API calls (`https://host` or `https://host/photo`).
        api_base: String,
        passphrase: String,
        is_quickconnect: bool,
    },
    PrivateItem {
        api_base: String,
        /// Normalized host (and non-default port if present), for credential matching.
        host: String,
        space: SynologySpace,
        item_id: u64,
    },
    PrivateAlbum {
        api_base: String,
        host: String,
        space: SynologySpace,
        album_id: u64,
    },
    PrivateFolder {
        api_base: String,
        host: String,
        space: SynologySpace,
        folder_id: u64,
    },
}

impl SynologyPhotosTarget {
    pub fn is_public(&self) -> bool {
        matches!(self, Self::PublicShare { .. })
    }
}

/// Media metadata extracted from a public Synology Photos share page.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SynologyPublicShareMedia {
    pub thumbnail_url: String,
    pub title: Option<String>,
    pub is_video: bool,
}

/// Media metadata extracted from a `SYNO.Foto[Team].Browse.Item` JSON response.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SynologyItemMeta {
    pub item_id: u64,
    pub unit_id: u64,
    pub cache_key: String,
    pub is_video: bool,
    pub title: Option<String>,
    pub space: SynologySpace,
}

/// Normalized host key (`host` or `host:port` for non-default ports), lowercased.
pub fn normalize_host_key(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let parsed = Url::parse(&with_scheme).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    match parsed.port() {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host),
    }
}

/// Whether `url` is a Synology Photos public share link or private SPA link.
pub fn is_synology_photos_url(url: &str) -> bool {
    parse_synology_photos_url(url).is_some()
}

/// Parse a Synology Photos URL (public share link or private `#/personal_space/...` link).
pub fn parse_synology_photos_url(url: &str) -> Option<SynologyPhotosTarget> {
    let parsed = Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host_only = parsed.host_str()?.to_ascii_lowercase();
    let origin = match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host_only, port),
        None => format!("{}://{}", parsed.scheme(), host_only),
    };
    let host_key = match parsed.port() {
        Some(port) => format!("{host_only}:{port}"),
        None => host_only.clone(),
    };

    // 1. Public share link: `[/photo]/mo/sharing/<passphrase>[/]`
    let path = parsed.path().trim_end_matches('/');
    if let Some((prefix, passphrase)) = split_public_share_path(path) {
        let api_base = if prefix.is_empty() {
            origin
        } else {
            format!("{origin}{prefix}")
        };
        let mut share_url = parsed.clone();
        share_url.set_fragment(None);
        let is_quickconnect =
            host_only == "quickconnect.to" || host_only.ends_with(".quickconnect.to");
        return Some(SynologyPhotosTarget::PublicShare {
            share_url: share_url.to_string(),
            api_base,
            passphrase: passphrase.to_string(),
            is_quickconnect,
        });
    }

    // 2. Private SPA link via hash fragment (`#/personal_space/...`, `#/shared_space/...`, `#/album/...`)
    let fragment = parsed.fragment()?;
    let frag_path = fragment.split('?').next().unwrap_or(fragment);
    let segments: Vec<&str> = frag_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return None;
    }

    let space = match segments[0] {
        "personal_space" => SynologySpace::Personal,
        "shared_space" => SynologySpace::Shared,
        "album" => SynologySpace::Unknown,
        _ => return None,
    };

    let api_base = if path == "/photo" || path.starts_with("/photo/") {
        format!("{origin}/photo")
    } else {
        origin
    };

    // Prefer an explicit `/item/<id>` segment anywhere in the fragment.
    if let Some(item_id) = find_numeric_segment_after(&segments, "item") {
        return Some(SynologyPhotosTarget::PrivateItem {
            api_base,
            host: host_key,
            space,
            item_id,
        });
    }

    // Album view: `#/album/album/<id>`, `#/personal_space/album/<id>`, `#/album/<id>`
    if let Some(album_id) = find_numeric_segment_after(&segments, "album") {
        return Some(SynologyPhotosTarget::PrivateAlbum {
            api_base,
            host: host_key,
            space,
            album_id,
        });
    }

    // Folder view: `#/personal_space/folder/<id>`, `#/shared_space/folder/<id>`
    if let Some(folder_id) = find_numeric_segment_after(&segments, "folder") {
        return Some(SynologyPhotosTarget::PrivateFolder {
            api_base,
            host: host_key,
            space,
            folder_id,
        });
    }

    None
}

fn split_public_share_path(path: &str) -> Option<(&str, &str)> {
    let (prefix, rest) = if let Some(rest) = path.strip_prefix("/photo/mo/sharing/") {
        ("/photo", rest)
    } else {
        ("", path.strip_prefix("/mo/sharing/")?)
    };
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    if !(4..=64).contains(&rest.len())
        || !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some((prefix, rest))
}

fn find_numeric_segment_after(segments: &[&str], marker: &str) -> Option<u64> {
    for pair in segments.windows(2) {
        if pair[0] == marker {
            if let Ok(id) = pair[1].parse::<u64>() {
                return Some(id);
            }
        }
    }
    None
}

/// Clean a Synology Photos `og:title` (decode `&nbsp;` and drop the `| Synology Photos` suffix).
fn clean_og_title(raw: String) -> Option<String> {
    let decoded = raw.replace("&nbsp;", " ").replace('\u{00a0}', " ");
    let trimmed = decoded.trim();
    let stripped = trimmed
        .strip_suffix("| Synology Photos")
        .map(str::trim)
        .unwrap_or(trimmed);
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Parse a public Synology Photos share page HTML into its thumbnail URL and title.
///
/// `final_url` is the URL after any HTTP redirects (important for QuickConnect),
/// used to resolve Synology's relative `og:image` (e.g. `Bj42b4lZe/cover.jpg`).
pub fn parse_public_share_page(html: &str, final_url: &str) -> Option<SynologyPublicShareMedia> {
    let og_image = extract_og_meta(html, "og:image")?;
    let base = Url::parse(final_url).ok()?;
    let thumbnail_url = base.join(og_image.trim()).ok()?.to_string();
    let title = extract_og_meta(html, "og:title").and_then(clean_og_title);
    let is_video = extract_og_meta(html, "og:video").is_some();
    Some(SynologyPublicShareMedia {
        thumbnail_url,
        title,
        is_video,
    })
}

/// Parse a `SYNO.Foto[Team].Browse.Item` JSON response (`method=get` or `method=list`).
///
/// Returns `Err(error_code)` when Synology reports `success: false` (e.g., `119` for expired SID).
pub fn parse_item_list_response(
    json: &serde_json::Value,
    space: SynologySpace,
) -> Result<Option<SynologyItemMeta>, i64> {
    if json.get("success").and_then(|v| v.as_bool()) != Some(true) {
        let code = json
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(|c| c.as_i64())
            .unwrap_or(-1);
        return Err(code);
    }

    let Some(item) = json
        .get("data")
        .and_then(|d| d.get("list"))
        .and_then(|l| l.as_array())
        .and_then(|a| a.first())
    else {
        return Ok(None);
    };

    let Some(item_id) = item.get("id").and_then(|v| v.as_u64()) else {
        return Ok(None);
    };
    let thumb = item.get("additional").and_then(|a| a.get("thumbnail"));
    let Some(cache_key) = thumb
        .and_then(|t| t.get("cache_key"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let unit_id = thumb
        .and_then(|t| t.get("unit_id"))
        .and_then(|v| v.as_u64())
        .unwrap_or(item_id);
    let is_video = item.get("type").and_then(|v| v.as_str()) == Some("video");
    let title = item
        .get("filename")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    Ok(Some(SynologyItemMeta {
        item_id,
        unit_id,
        cache_key: cache_key.to_string(),
        is_video,
        title,
        space,
    }))
}

/// Extract an album's name from a `SYNO.Foto.Browse.Album` (`method=get`) response.
pub fn parse_album_name_response(json: &serde_json::Value) -> Option<String> {
    if json.get("success").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    json.get("data")
        .and_then(|d| d.get("list"))
        .and_then(|l| l.as_array())
        .and_then(|a| a.first())
        .and_then(|album| album.get("name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Build the `SYNO.Foto[Team].Thumbnail` GET URL for an authenticated session.
pub fn build_thumbnail_url(
    api_base: &str,
    space: SynologySpace,
    unit_id: u64,
    cache_key: &str,
    sid: &str,
) -> String {
    let api = match space {
        SynologySpace::Shared => "SYNO.FotoTeam.Thumbnail",
        SynologySpace::Personal | SynologySpace::Unknown => "SYNO.Foto.Thumbnail",
    };
    format!(
        "{}/webapi/entry.cgi?api={}&version=2&method=get&mode=download&id={}&type=unit&size=xl&cache_key={}&_sid={}",
        api_base.trim_end_matches('/'),
        api,
        unit_id,
        urlencoding::encode(cache_key),
        urlencoding::encode(sid),
    )
}

/// Check if a `Content-Disposition` header filename looks like a video.
pub fn is_video_filename(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    [
        ".mp4", ".mov", ".m4v", ".mkv", ".avi", ".webm", ".mts", ".3gp",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// Human-readable description for common Synology DSM API error codes.
pub fn describe_syno_error(code: i64) -> &'static str {
    match code {
        101 => "Invalid API parameters",
        105 => "Insufficient permissions for this item",
        119 => "Session expired",
        400 => "Invalid account or password",
        401 => "Account disabled",
        402 => "Permission denied",
        403 => "2FA OTP required (run `patto-auth synology login`)",
        404 => "Invalid 2FA OTP code",
        406 => "2FA is enforced for this account",
        407 => "Blocked IP address",
        _ => "Synology API error",
    }
}

// ============================================================================
// Network + Credentials (requires `oembed` feature: reqwest + toml)
// ============================================================================

#[cfg(feature = "oembed")]
pub mod client {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    use super::*;
    use crate::utils::BROWSER_USER_AGENT;

    pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
    pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
    pub const DEFAULT_DEVICE_NAME: &str = "patto";

    #[derive(Debug, Clone, Serialize, Deserialize, Default)]
    pub struct CredentialsFile {
        #[serde(default)]
        pub synology_photos: Vec<SynologyCredential>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct SynologyCredential {
        pub hosts: Vec<String>,
        pub account: String,
        pub password: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub device_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub device_name: Option<String>,
    }

    impl SynologyCredential {
        pub fn matches_host(&self, target_host: &str) -> bool {
            let Some(target) = normalize_host_key(target_host) else {
                return false;
            };
            let target_bare = target.split(':').next().unwrap_or(&target);
            self.hosts.iter().any(|configured| {
                let Some(norm) = normalize_host_key(configured) else {
                    return false;
                };
                if norm == target {
                    return true;
                }
                // Allow a bare hostname in config (e.g. `nas.tailnet.ts.net`) to match `nas.tailnet.ts.net:5001`.
                !norm.contains(':') && norm == target_bare
            })
        }
    }

    #[derive(Debug, Clone)]
    pub struct SynologySession {
        pub sid: String,
        pub synotoken: Option<String>,
        pub device_id: Option<String>,
    }

    /// Cached thumbnail lookup info for a private Synology Photos URL.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct PrivateThumbMeta {
        pub api_base: String,
        pub host: String,
        pub space: SynologySpace,
        pub unit_id: u64,
        pub cache_key: String,
        pub is_video: bool,
        pub title: Option<String>,
    }

    /// Resolved preview metadata for either a public share or a private item/album/folder.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum ResolvedMedia {
        Public(SynologyPublicShareMedia),
        Private(PrivateThumbMeta),
    }

    impl ResolvedMedia {
        pub fn is_video(&self) -> bool {
            match self {
                Self::Public(m) => m.is_video,
                Self::Private(m) => m.is_video,
            }
        }

        pub fn title(&self) -> Option<&str> {
            match self {
                Self::Public(m) => m.title.as_deref(),
                Self::Private(m) => m.title.as_deref(),
            }
        }
    }

    static SESSION_CACHE: LazyLock<Mutex<HashMap<String, SynologySession>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    static ASYNC_CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
        reqwest::Client::builder()
            .user_agent(BROWSER_USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .ok()
    });

    /// Default path for the user-level credentials file (`~/.config/patto/credentials.toml`).
    pub fn credentials_path() -> Option<PathBuf> {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return Some(PathBuf::from(xdg).join("patto").join("credentials.toml"));
            }
        }
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .ok()?;
        if home.trim().is_empty() {
            return None;
        }
        Some(
            PathBuf::from(home)
                .join(".config")
                .join("patto")
                .join("credentials.toml"),
        )
    }

    pub fn load_credentials_file() -> CredentialsFile {
        let Some(path) = credentials_path() else {
            return CredentialsFile::default();
        };
        let Ok(contents) = std::fs::read_to_string(path) else {
            return CredentialsFile::default();
        };
        toml::from_str(&contents).unwrap_or_default()
    }

    /// Load credentials from `~/.config/patto/credentials.toml` plus optional environment variables.
    pub fn load_credentials() -> Vec<SynologyCredential> {
        let mut creds = load_credentials_file().synology_photos;
        if let (Ok(hosts_raw), Ok(account), Ok(password)) = (
            std::env::var("PATTO_SYNOLOGY_HOSTS"),
            std::env::var("PATTO_SYNOLOGY_ACCOUNT"),
            std::env::var("PATTO_SYNOLOGY_PASSWORD"),
        ) {
            let hosts: Vec<String> = hosts_raw
                .split(',')
                .filter_map(normalize_host_key)
                .collect();
            if !hosts.is_empty() && !account.is_empty() {
                creds.insert(
                    0,
                    SynologyCredential {
                        hosts,
                        account,
                        password,
                        device_id: std::env::var("PATTO_SYNOLOGY_DEVICE_ID")
                            .ok()
                            .filter(|s| !s.is_empty()),
                        device_name: std::env::var("PATTO_SYNOLOGY_DEVICE_NAME")
                            .ok()
                            .filter(|s| !s.is_empty()),
                    },
                );
            }
        }
        creds
    }

    pub fn find_credential_for_host(host: &str) -> Option<SynologyCredential> {
        load_credentials()
            .into_iter()
            .find(|c| c.matches_host(host))
    }

    /// Upsert a Synology Photos credential entry into `~/.config/patto/credentials.toml` (0600 on Unix).
    pub fn save_credential(mut cred: SynologyCredential) -> anyhow::Result<PathBuf> {
        let path = credentials_path().ok_or_else(|| {
            anyhow::anyhow!("Could not determine config directory (HOME / XDG_CONFIG_HOME)")
        })?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Normalize configured hosts.
        cred.hosts = cred
            .hosts
            .iter()
            .filter_map(|h| normalize_host_key(h))
            .collect();
        cred.hosts.sort();
        cred.hosts.dedup();
        if cred.hosts.is_empty() {
            anyhow::bail!("At least one valid host is required");
        }

        let mut file = load_credentials_file();
        if let Some(existing) = file.synology_photos.iter_mut().find(|entry| {
            entry.hosts.iter().any(|h| {
                cred.hosts
                    .iter()
                    .any(|nh| normalize_host_key(h).as_deref() == Some(nh.as_str()))
            })
        }) {
            *existing = cred;
        } else {
            file.synology_photos.push(cred);
        }

        write_credentials_file(&path, &file)?;
        Ok(path)
    }

    /// Remove any credential entry matching `host`. Returns whether an entry was removed.
    pub fn remove_credential_for_host(host: &str) -> anyhow::Result<bool> {
        let path = credentials_path()
            .ok_or_else(|| anyhow::anyhow!("Could not determine config directory"))?;
        let mut file = load_credentials_file();
        let before = file.synology_photos.len();
        file.synology_photos.retain(|c| !c.matches_host(host));
        if file.synology_photos.len() == before {
            return Ok(false);
        }
        write_credentials_file(&path, &file)?;
        Ok(true)
    }

    fn write_credentials_file(path: &PathBuf, file: &CredentialsFile) -> anyhow::Result<()> {
        let contents = toml::to_string_pretty(file)?;
        std::fs::write(path, contents)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    fn encode_form(params: &[(&str, String)]) -> String {
        params
            .iter()
            .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
            .collect::<Vec<_>>()
            .join("&")
    }

    fn login_form_params(
        account: &str,
        password: &str,
        otp_code: Option<&str>,
        device_id: Option<&str>,
        device_name: &str,
    ) -> Vec<(&'static str, String)> {
        let mut params = vec![
            ("api", "SYNO.API.Auth".to_string()),
            ("version", "6".to_string()),
            ("method", "login".to_string()),
            ("account", account.to_string()),
            ("passwd", password.to_string()),
            ("session", "Photos".to_string()),
            ("format", "sid".to_string()),
            ("enable_syno_token", "yes".to_string()),
        ];
        if let Some(otp) = otp_code.filter(|s| !s.trim().is_empty()) {
            params.push(("otp_code", otp.trim().to_string()));
            params.push(("enable_device_token", "yes".to_string()));
            params.push(("device_name", device_name.to_string()));
        } else if let Some(did) = device_id.filter(|s| !s.trim().is_empty()) {
            params.push(("device_id", did.trim().to_string()));
            params.push(("device_name", device_name.to_string()));
        }
        params
    }

    fn parse_login_response(json: &Value) -> Result<SynologySession, String> {
        if json.get("success").and_then(|v| v.as_bool()) != Some(true) {
            let code = json
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(|c| c.as_i64())
                .unwrap_or(-1);
            return Err(format!("{} (code {})", describe_syno_error(code), code));
        }
        let data = json
            .get("data")
            .ok_or_else(|| "Missing data in SYNO.API.Auth response".to_string())?;
        let sid = data
            .get("sid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing sid in SYNO.API.Auth response".to_string())?
            .to_string();
        let synotoken = data
            .get("synotoken")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let device_id = data
            .get("did")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok(SynologySession {
            sid,
            synotoken,
            device_id,
        })
    }

    /// Blocking login for `patto-auth` CLI and `patto-preview-tui`.
    pub fn login_blocking(
        api_base: &str,
        account: &str,
        password: &str,
        otp_code: Option<&str>,
        device_id: Option<&str>,
        device_name: Option<&str>,
    ) -> Result<SynologySession, String> {
        let client = reqwest::blocking::Client::builder()
            .user_agent(BROWSER_USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
        let url = format!("{}/webapi/entry.cgi", api_base.trim_end_matches('/'));
        let params = login_form_params(
            account,
            password,
            otp_code,
            device_id,
            device_name.unwrap_or(DEFAULT_DEVICE_NAME),
        );
        let resp = client
            .post(&url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encode_form(&params))
            .send()
            .map_err(|e| format!("Failed to connect to {url}: {e}"))?;
        let json: Value = resp
            .json()
            .map_err(|e| format!("Failed to parse login JSON: {e}"))?;
        parse_login_response(&json)
    }

    async fn login_async(
        client: &reqwest::Client,
        api_base: &str,
        cred: &SynologyCredential,
    ) -> Result<SynologySession, String> {
        let url = format!("{}/webapi/entry.cgi", api_base.trim_end_matches('/'));
        let params = login_form_params(
            &cred.account,
            &cred.password,
            None,
            cred.device_id.as_deref(),
            cred.device_name.as_deref().unwrap_or(DEFAULT_DEVICE_NAME),
        );
        let resp = client
            .post(&url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encode_form(&params))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to Synology NAS: {e}"))?;
        let json: Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse login JSON: {e}"))?;
        parse_login_response(&json)
    }

    async fn get_or_login_async(
        client: &reqwest::Client,
        api_base: &str,
        cred: &SynologyCredential,
        force_refresh: bool,
    ) -> Result<SynologySession, String> {
        if !force_refresh {
            if let Some(session) = SESSION_CACHE.lock().unwrap().get(api_base).cloned() {
                return Ok(session);
            }
        }
        let session = login_async(client, api_base, cred).await?;
        SESSION_CACHE
            .lock()
            .unwrap()
            .insert(api_base.to_string(), session.clone());
        Ok(session)
    }

    fn get_or_login_blocking(
        api_base: &str,
        cred: &SynologyCredential,
        force_refresh: bool,
    ) -> Result<SynologySession, String> {
        if !force_refresh {
            if let Some(session) = SESSION_CACHE.lock().unwrap().get(api_base).cloned() {
                return Ok(session);
            }
        }
        let session = login_blocking(
            api_base,
            &cred.account,
            &cred.password,
            None,
            cred.device_id.as_deref(),
            cred.device_name.as_deref(),
        )?;
        SESSION_CACHE
            .lock()
            .unwrap()
            .insert(api_base.to_string(), session.clone());
        Ok(session)
    }

    fn item_api_name(space: SynologySpace) -> &'static str {
        match space {
            SynologySpace::Shared => "SYNO.FotoTeam.Browse.Item",
            SynologySpace::Personal | SynologySpace::Unknown => "SYNO.Foto.Browse.Item",
        }
    }

    fn build_item_query_params(
        target: &SynologyPhotosTarget,
        space: SynologySpace,
        sid: &str,
    ) -> Vec<(&'static str, String)> {
        let api = item_api_name(space);
        let mut params = vec![
            ("api", api.to_string()),
            ("version", "1".to_string()),
            ("additional", r#"["thumbnail"]"#.to_string()),
            ("_sid", sid.to_string()),
        ];
        match target {
            SynologyPhotosTarget::PrivateItem { item_id, .. } => {
                params.push(("method", "get".to_string()));
                params.push(("id", format!("[{item_id}]")));
            }
            SynologyPhotosTarget::PrivateAlbum { album_id, .. } => {
                params.push(("method", "list".to_string()));
                params.push(("album_id", album_id.to_string()));
                params.push(("offset", "0".to_string()));
                params.push(("limit", "1".to_string()));
            }
            SynologyPhotosTarget::PrivateFolder { folder_id, .. } => {
                params.push(("method", "list".to_string()));
                params.push(("folder_id", folder_id.to_string()));
                params.push(("offset", "0".to_string()));
                params.push(("limit", "1".to_string()));
            }
            SynologyPhotosTarget::PublicShare { .. } => {}
        }
        params
    }

    async fn fetch_private_meta_once_async(
        client: &reqwest::Client,
        target: &SynologyPhotosTarget,
        api_base: &str,
        host: &str,
        space: SynologySpace,
        session: &SynologySession,
    ) -> Result<Option<PrivateThumbMeta>, i64> {
        let endpoint = format!("{}/webapi/entry.cgi", api_base.trim_end_matches('/'));
        let spaces_to_try: &[SynologySpace] = match space {
            SynologySpace::Unknown => &[SynologySpace::Personal, SynologySpace::Shared],
            other => &[other],
        };

        for &try_space in spaces_to_try {
            let params = build_item_query_params(target, try_space, &session.sid);
            let mut req = client
                .post(&endpoint)
                .header("Cookie", format!("id={}", session.sid))
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(encode_form(&params));
            if let Some(token) = &session.synotoken {
                req = req.header("X-SYNO-TOKEN", token);
            }
            let Ok(resp) = req.send().await else {
                return Err(-1);
            };
            let Ok(json) = resp.json::<Value>().await else {
                return Err(-1);
            };
            match parse_item_list_response(&json, try_space) {
                Ok(Some(mut meta)) => {
                    // For albums, try to fetch the album name as the title.
                    if let SynologyPhotosTarget::PrivateAlbum { album_id, .. } = target {
                        let album_params = [
                            ("api", "SYNO.Foto.Browse.Album".to_string()),
                            ("version", "1".to_string()),
                            ("method", "get".to_string()),
                            ("id", format!("[{album_id}]")),
                            ("_sid", session.sid.clone()),
                        ];
                        let mut areq = client
                            .post(&endpoint)
                            .header("Cookie", format!("id={}", session.sid))
                            .header(
                                reqwest::header::CONTENT_TYPE,
                                "application/x-www-form-urlencoded",
                            )
                            .body(encode_form(&album_params));
                        if let Some(token) = &session.synotoken {
                            areq = areq.header("X-SYNO-TOKEN", token);
                        }
                        if let Ok(aresp) = areq.send().await {
                            if let Ok(ajson) = aresp.json::<Value>().await {
                                if let Some(name) = parse_album_name_response(&ajson) {
                                    meta.title = Some(name);
                                }
                            }
                        }
                    }
                    return Ok(Some(PrivateThumbMeta {
                        api_base: api_base.to_string(),
                        host: host.to_string(),
                        space: meta.space,
                        unit_id: meta.unit_id,
                        cache_key: meta.cache_key,
                        is_video: meta.is_video,
                        title: meta.title,
                    }));
                }
                Ok(None) => continue,
                Err(code) => return Err(code),
            }
        }
        Ok(None)
    }

    /// Resolve a Synology Photos URL (public share or private link) asynchronously.
    pub async fn resolve_media_async(url: &str) -> Result<ResolvedMedia, String> {
        let target = parse_synology_photos_url(url)
            .ok_or_else(|| "Invalid Synology Photos URL".to_string())?;
        let client = ASYNC_CLIENT
            .as_ref()
            .ok_or_else(|| "Failed to build HTTP client".to_string())?;

        match &target {
            SynologyPhotosTarget::PublicShare { share_url, .. } => {
                let resp = client
                    .get(share_url)
                    .send()
                    .await
                    .map_err(|e| format!("Failed to fetch Synology Photos share page: {e}"))?;
                let final_url = resp.url().to_string();
                let html = resp
                    .text()
                    .await
                    .map_err(|e| format!("Failed to read Synology Photos share page: {e}"))?;
                let media = parse_public_share_page(&html, &final_url).ok_or_else(|| {
                    "No preview found; is the share link public without a password?".to_string()
                })?;
                Ok(ResolvedMedia::Public(media))
            }
            SynologyPhotosTarget::PrivateItem {
                api_base,
                host,
                space,
                ..
            }
            | SynologyPhotosTarget::PrivateAlbum {
                api_base,
                host,
                space,
                ..
            }
            | SynologyPhotosTarget::PrivateFolder {
                api_base,
                host,
                space,
                ..
            } => {
                let cred = find_credential_for_host(host).ok_or_else(|| {
                    format!(
                        "No Synology Photos credentials configured for {host} (run `patto-auth synology login`)"
                    )
                })?;
                let session = get_or_login_async(client, api_base, &cred, false).await?;
                match fetch_private_meta_once_async(
                    client, &target, api_base, host, *space, &session,
                )
                .await
                {
                    Ok(Some(meta)) => Ok(ResolvedMedia::Private(meta)),
                    Ok(None) => Err("Synology Photos item not found".to_string()),
                    Err(code) if code == 119 || code == 105 => {
                        let fresh = get_or_login_async(client, api_base, &cred, true).await?;
                        match fetch_private_meta_once_async(
                            client, &target, api_base, host, *space, &fresh,
                        )
                        .await
                        {
                            Ok(Some(meta)) => Ok(ResolvedMedia::Private(meta)),
                            Ok(None) => Err("Synology Photos item not found".to_string()),
                            Err(c) => Err(format!("{} (code {})", describe_syno_error(c), c)),
                        }
                    }
                    Err(code) => Err(format!("{} (code {})", describe_syno_error(code), code)),
                }
            }
        }
    }

    /// Download thumbnail image bytes and content-type for a resolved private item asynchronously.
    pub async fn fetch_private_thumbnail_async(
        meta: &PrivateThumbMeta,
    ) -> Result<(Vec<u8>, String), String> {
        let client = ASYNC_CLIENT
            .as_ref()
            .ok_or_else(|| "Failed to build HTTP client".to_string())?;
        let cred = find_credential_for_host(&meta.host).ok_or_else(|| {
            format!(
                "No Synology Photos credentials configured for {}",
                meta.host
            )
        })?;

        for attempt in 0..2 {
            let session = get_or_login_async(client, &meta.api_base, &cred, attempt > 0).await?;
            let thumb_url = build_thumbnail_url(
                &meta.api_base,
                meta.space,
                meta.unit_id,
                &meta.cache_key,
                &session.sid,
            );
            let mut req = client
                .get(&thumb_url)
                .header("Cookie", format!("id={}", session.sid));
            if let Some(token) = &session.synotoken {
                req = req.header("X-SYNO-TOKEN", token);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| format!("Failed to fetch Synology thumbnail: {e}"))?;
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("image/jpeg")
                .to_string();
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("Failed to read Synology thumbnail bytes: {e}"))?;
            if content_type.starts_with("image/") {
                return Ok((bytes.to_vec(), content_type));
            }
            // Synology returns JSON with error code 119 when SID expired.
            if attempt == 0 {
                continue;
            }
            return Err("Synology Photos returned non-image thumbnail response".to_string());
        }
        Err("Failed to fetch Synology Photos thumbnail".to_string())
    }

    /// Blocking thumbnail byte fetch for `patto-preview-tui`.
    pub fn fetch_thumbnail_bytes_blocking(url: &str) -> Result<Vec<u8>, String> {
        let target = parse_synology_photos_url(url)
            .ok_or_else(|| "Invalid Synology Photos URL".to_string())?;
        let client = reqwest::blocking::Client::builder()
            .user_agent(BROWSER_USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"))?;

        match &target {
            SynologyPhotosTarget::PublicShare { share_url, .. } => {
                let resp = client
                    .get(share_url)
                    .send()
                    .map_err(|e| format!("fetch error: {e}"))?;
                let final_url = resp.url().to_string();
                let html = resp.text().map_err(|e| format!("read error: {e}"))?;
                let media = parse_public_share_page(&html, &final_url)
                    .ok_or_else(|| "no Synology Photos thumbnail (not public?)".to_string())?;
                let bytes = client
                    .get(&media.thumbnail_url)
                    .send()
                    .and_then(|r| r.error_for_status())
                    .and_then(|r| r.bytes())
                    .map_err(|e| format!("thumbnail fetch error: {e}"))?;
                Ok(bytes.to_vec())
            }
            SynologyPhotosTarget::PrivateItem {
                api_base,
                host,
                space,
                ..
            }
            | SynologyPhotosTarget::PrivateAlbum {
                api_base,
                host,
                space,
                ..
            }
            | SynologyPhotosTarget::PrivateFolder {
                api_base,
                host,
                space,
                ..
            } => {
                let cred = find_credential_for_host(host).ok_or_else(|| {
                    format!("Synology Photos credentials not configured for {host}")
                })?;
                let endpoint = format!("{}/webapi/entry.cgi", api_base.trim_end_matches('/'));
                let spaces_to_try: &[SynologySpace] = match *space {
                    SynologySpace::Unknown => &[SynologySpace::Personal, SynologySpace::Shared],
                    other => &[other],
                };

                for attempt in 0..2 {
                    let session = get_or_login_blocking(api_base, &cred, attempt > 0)?;
                    let mut meta_opt = None;
                    let mut expired = false;
                    for &try_space in spaces_to_try {
                        let params = build_item_query_params(&target, try_space, &session.sid);
                        let mut req = client
                            .post(&endpoint)
                            .header("Cookie", format!("id={}", session.sid))
                            .header(
                                reqwest::header::CONTENT_TYPE,
                                "application/x-www-form-urlencoded",
                            )
                            .body(encode_form(&params));
                        if let Some(token) = &session.synotoken {
                            req = req.header("X-SYNO-TOKEN", token);
                        }
                        let resp = req.send().map_err(|e| format!("fetch error: {e}"))?;
                        let json: Value = resp.json().map_err(|e| format!("json error: {e}"))?;
                        match parse_item_list_response(&json, try_space) {
                            Ok(Some(m)) => {
                                meta_opt = Some(m);
                                break;
                            }
                            Ok(None) => continue,
                            Err(119 | 105) if attempt == 0 => {
                                expired = true;
                                break;
                            }
                            Err(code) => {
                                return Err(format!(
                                    "{} (code {})",
                                    describe_syno_error(code),
                                    code
                                ))
                            }
                        }
                    }
                    if expired {
                        continue;
                    }
                    let meta =
                        meta_opt.ok_or_else(|| "Synology Photos item not found".to_string())?;
                    let thumb_url = build_thumbnail_url(
                        api_base,
                        meta.space,
                        meta.unit_id,
                        &meta.cache_key,
                        &session.sid,
                    );
                    let mut req = client
                        .get(&thumb_url)
                        .header("Cookie", format!("id={}", session.sid));
                    if let Some(token) = &session.synotoken {
                        req = req.header("X-SYNO-TOKEN", token);
                    }
                    let resp = req
                        .send()
                        .and_then(|r| r.error_for_status())
                        .map_err(|e| format!("thumbnail fetch error: {e}"))?;
                    let content_type = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let bytes = resp.bytes().map_err(|e| format!("read error: {e}"))?;
                    if content_type.starts_with("image/") {
                        return Ok(bytes.to_vec());
                    }
                    if attempt == 0 {
                        continue;
                    }
                    return Err("Synology Photos returned non-image thumbnail".to_string());
                }
                Err("Failed to fetch Synology Photos thumbnail".to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_public_share_urls() {
        assert_eq!(
            parse_synology_photos_url("https://photos.ompugao.com/mo/sharing/Bj42b4lZe"),
            Some(SynologyPhotosTarget::PublicShare {
                share_url: "https://photos.ompugao.com/mo/sharing/Bj42b4lZe".into(),
                api_base: "https://photos.ompugao.com".into(),
                passphrase: "Bj42b4lZe".into(),
                is_quickconnect: false,
            })
        );
        assert_eq!(
            parse_synology_photos_url("https://nas.tailnet.ts.net:5001/photo/mo/sharing/AbCd1234/"),
            Some(SynologyPhotosTarget::PublicShare {
                share_url: "https://nas.tailnet.ts.net:5001/photo/mo/sharing/AbCd1234/".into(),
                api_base: "https://nas.tailnet.ts.net:5001/photo".into(),
                passphrase: "AbCd1234".into(),
                is_quickconnect: false,
            })
        );
        assert_eq!(
            parse_synology_photos_url("https://myid.quickconnect.to/mo/sharing/XyZ98765"),
            Some(SynologyPhotosTarget::PublicShare {
                share_url: "https://myid.quickconnect.to/mo/sharing/XyZ98765".into(),
                api_base: "https://myid.quickconnect.to".into(),
                passphrase: "XyZ98765".into(),
                is_quickconnect: true,
            })
        );
    }

    #[test]
    fn parse_private_item_album_folder_urls() {
        assert_eq!(
            parse_synology_photos_url(
                "https://photos.ompugao.com/#/personal_space/timeline/item/111730"
            ),
            Some(SynologyPhotosTarget::PrivateItem {
                api_base: "https://photos.ompugao.com".into(),
                host: "photos.ompugao.com".into(),
                space: SynologySpace::Personal,
                item_id: 111730,
            })
        );
        assert_eq!(
            parse_synology_photos_url(
                "https://photos.ompugao.com/#/personal_space/timeline/item/111706"
            ),
            Some(SynologyPhotosTarget::PrivateItem {
                api_base: "https://photos.ompugao.com".into(),
                host: "photos.ompugao.com".into(),
                space: SynologySpace::Personal,
                item_id: 111706,
            })
        );
        assert_eq!(
            parse_synology_photos_url(
                "https://nas.tailnet.ts.net:5001/photo/#/shared_space/folder/5/item/99"
            ),
            Some(SynologyPhotosTarget::PrivateItem {
                api_base: "https://nas.tailnet.ts.net:5001/photo".into(),
                host: "nas.tailnet.ts.net:5001".into(),
                space: SynologySpace::Shared,
                item_id: 99,
            })
        );
        assert_eq!(
            parse_synology_photos_url("https://photos.ompugao.com/#/album/album/42"),
            Some(SynologyPhotosTarget::PrivateAlbum {
                api_base: "https://photos.ompugao.com".into(),
                host: "photos.ompugao.com".into(),
                space: SynologySpace::Unknown,
                album_id: 42,
            })
        );
        assert_eq!(
            parse_synology_photos_url("https://photos.ompugao.com/#/personal_space/folder/12"),
            Some(SynologyPhotosTarget::PrivateFolder {
                api_base: "https://photos.ompugao.com".into(),
                host: "photos.ompugao.com".into(),
                space: SynologySpace::Personal,
                folder_id: 12,
            })
        );
    }

    #[test]
    fn non_synology_urls_are_rejected() {
        assert!(!is_synology_photos_url("https://photos.app.goo.gl/abc"));
        assert!(!is_synology_photos_url(
            "https://example.com/#/other/item/1"
        ));
        assert!(!is_synology_photos_url(
            "https://example.com/as/sharing/AbCd1234"
        ));
        assert!(!is_synology_photos_url("./local.pdf"));
    }

    #[test]
    fn parse_real_public_share_html() {
        let html = r#"<head>
            <meta property="og:title" content="2025年07月&nbsp;|&nbsp;Synology&nbsp;Photos" />
            <meta property="og:image" content="Bj42b4lZe/cover.jpg" />
        </head>"#;
        let media =
            parse_public_share_page(html, "https://photos.ompugao.com/mo/sharing/Bj42b4lZe")
                .unwrap();
        assert_eq!(
            media.thumbnail_url,
            "https://photos.ompugao.com/mo/sharing/Bj42b4lZe/cover.jpg"
        );
        assert_eq!(media.title.as_deref(), Some("2025年07月"));
        assert!(!media.is_video);
    }

    #[test]
    fn parse_item_response_photo_and_video() {
        let photo_json = serde_json::json!({
            "success": true,
            "data": {
                "list": [{
                    "id": 111706,
                    "filename": "IMG_1234.JPG",
                    "type": "photo",
                    "additional": {
                        "thumbnail": {
                            "unit_id": 111706,
                            "cache_key": "111706_1700000000"
                        }
                    }
                }]
            }
        });
        let meta = parse_item_list_response(&photo_json, SynologySpace::Personal)
            .unwrap()
            .unwrap();
        assert_eq!(meta.item_id, 111706);
        assert_eq!(meta.unit_id, 111706);
        assert_eq!(meta.cache_key, "111706_1700000000");
        assert!(!meta.is_video);
        assert_eq!(meta.title.as_deref(), Some("IMG_1234.JPG"));

        let video_json = serde_json::json!({
            "success": true,
            "data": {
                "list": [{
                    "id": 111730,
                    "filename": "VID_0001.MP4",
                    "type": "video",
                    "additional": {
                        "thumbnail": {
                            "unit_id": 111730,
                            "cache_key": "111730_1700000001"
                        }
                    }
                }]
            }
        });
        let meta = parse_item_list_response(&video_json, SynologySpace::Personal)
            .unwrap()
            .unwrap();
        assert!(meta.is_video);

        let expired = serde_json::json!({ "success": false, "error": { "code": 119 } });
        assert_eq!(
            parse_item_list_response(&expired, SynologySpace::Personal),
            Err(119)
        );
    }
}
