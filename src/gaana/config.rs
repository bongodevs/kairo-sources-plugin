use std::fmt;
use std::net::Ipv4Addr;

use kairo_plugin_api::{Host, PluginError};
use serde::Deserialize;
use serde_json::Value;

pub(crate) const MAX_TRACKS: usize = 1_000;
const DEFAULT_API_ENDPOINT: &str = "https://gaana.com/apiv2";
const DEFAULT_STREAM_ENDPOINT: &str = "https://gaana.com/api/stream-url";
const DEFAULT_STREAM_QUALITY: &str = "high";
const ALLOWED_QUALITIES: [&str; 3] = ["high", "medium", "low"];
const DEFAULT_SEARCH_LIMIT: usize = 10;
const DEFAULT_PLAYLIST_LIMIT: usize = 50;
const DEFAULT_ALBUM_LIMIT: usize = 50;
const DEFAULT_ARTIST_LIMIT: usize = 20;

pub(crate) struct Config {
    pub(crate) stream_key: [u8; 16],
    pub(crate) stream_iv: [u8; 16],
    pub(crate) stream_quality: String,
    pub(crate) search_limit: usize,
    pub(crate) playlist_load_limit: usize,
    pub(crate) album_load_limit: usize,
    pub(crate) artist_load_limit: usize,
    api_endpoint: Option<String>,
    stream_endpoint: Option<String>,
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("stream_key", &"[REDACTED]")
            .field("stream_iv", &"[REDACTED]")
            .field("stream_quality", &self.stream_quality)
            .field("search_limit", &self.search_limit)
            .field("playlist_load_limit", &self.playlist_load_limit)
            .field("album_load_limit", &self.album_load_limit)
            .field("artist_load_limit", &self.artist_load_limit)
            .field("api_endpoint", &self.api_endpoint)
            .field("stream_endpoint", &self.stream_endpoint)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireConfig {
    #[serde(default = "default_true", rename = "enabled")]
    _enabled: bool,
    stream_key: String,
    stream_iv: String,
    #[serde(default = "default_stream_quality")]
    stream_quality: String,
    #[serde(default = "default_search_limit")]
    search_limit: usize,
    #[serde(default = "default_playlist_limit")]
    playlist_load_limit: usize,
    #[serde(default = "default_album_limit")]
    album_load_limit: usize,
    #[serde(default = "default_artist_limit")]
    artist_load_limit: usize,
    #[serde(default)]
    api_endpoint: Option<String>,
    #[serde(default)]
    stream_endpoint: Option<String>,
}

impl Config {
    pub(crate) fn enabled(value: &Value) -> Result<bool, PluginError> {
        match value.get("enabled") {
            None => Ok(true),
            Some(Value::Bool(enabled)) => Ok(*enabled),
            Some(_) => Err(PluginError::common("gaana enabled must be a boolean")),
        }
    }

    pub(crate) fn parse(host: &Host, value: Value) -> Result<Self, PluginError> {
        Self::parse_with_warn(value, |message| host.warn(message))
    }

    pub(crate) fn parse_with_warn(
        value: Value,
        mut warn: impl FnMut(&str),
    ) -> Result<Self, PluginError> {
        let config: WireConfig = serde_json::from_value(value)
            .map_err(|error| PluginError::common(format!("invalid gaana config: {error}")))?;
        let stream_key: [u8; 16] = config.stream_key.as_bytes().try_into().map_err(|_| {
            PluginError::common("gaana streamKey must contain exactly 16 UTF-8 bytes")
        })?;
        let stream_iv: [u8; 16] = config.stream_iv.as_bytes().try_into().map_err(|_| {
            PluginError::common("gaana streamIv must contain exactly 16 UTF-8 bytes")
        })?;
        if !ALLOWED_QUALITIES.contains(&config.stream_quality.as_str()) {
            return Err(PluginError::common(format!(
                "gaana streamQuality must be one of: {}",
                ALLOWED_QUALITIES.join(", ")
            )));
        }
        if let Some(endpoint) = &config.api_endpoint {
            validate_endpoint("gaana apiEndpoint", endpoint)?;
        }
        if let Some(endpoint) = &config.stream_endpoint {
            validate_endpoint("gaana streamEndpoint", endpoint)?;
        }

        Ok(Self {
            stream_key,
            stream_iv,
            stream_quality: config.stream_quality,
            search_limit: clamp_limit(&mut warn, "searchLimit", config.search_limit),
            playlist_load_limit: clamp_limit(
                &mut warn,
                "playlistLoadLimit",
                config.playlist_load_limit,
            ),
            album_load_limit: clamp_limit(&mut warn, "albumLoadLimit", config.album_load_limit),
            artist_load_limit: clamp_limit(&mut warn, "artistLoadLimit", config.artist_load_limit),
            api_endpoint: config.api_endpoint,
            stream_endpoint: config.stream_endpoint,
        })
    }

    pub(crate) fn api_endpoint(&self) -> &str {
        self.api_endpoint.as_deref().unwrap_or(DEFAULT_API_ENDPOINT)
    }

    pub(crate) fn stream_endpoint(&self) -> &str {
        self.stream_endpoint.as_deref().unwrap_or(DEFAULT_STREAM_ENDPOINT)
    }
}

fn clamp_limit(warn: &mut impl FnMut(&str), field: &str, value: usize) -> usize {
    let clamped = value.clamp(1, MAX_TRACKS);
    if clamped != value {
        warn(&format!("gaana {field} {value} was clamped to {clamped} (1..={MAX_TRACKS})"));
    }
    clamped
}

fn validate_endpoint(field: &str, endpoint: &str) -> Result<(), PluginError> {
    if endpoint.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(PluginError::common(format!("{field} must not contain whitespace")));
    }
    if let Some(rest) = endpoint.strip_prefix("https://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.is_empty() || authority.contains('@') {
            return Err(PluginError::common(format!("{field} must be a valid https URL")));
        }
        return Ok(());
    }
    if let Some(rest) = endpoint.strip_prefix("http://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if !authority.is_empty() && !authority.contains('@') && is_loopback_authority(authority) {
            return Ok(());
        }
        return Err(PluginError::common(format!(
            "{field} requires https:// (http:// is allowed only for loopback addresses)"
        )));
    }
    Err(PluginError::common(format!("{field} must use https://")))
}

fn is_loopback_authority(authority: &str) -> bool {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((host, suffix)) = bracketed.split_once(']') else {
            return false;
        };
        if !valid_optional_port(suffix) {
            return false;
        }
        return host == "::1";
    }
    let (host, port_suffix) = match authority.rsplit_once(':') {
        Some((h, port)) if !h.contains(':') => (h, Some(port)),
        _ => (authority, None),
    };
    if let Some(port) = port_suffix
        && port.parse::<u16>().is_err()
    {
        return false;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

fn valid_optional_port(suffix: &str) -> bool {
    suffix.is_empty() || suffix.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok())
}

const fn default_true() -> bool {
    true
}

fn default_stream_quality() -> String {
    String::from(DEFAULT_STREAM_QUALITY)
}

const fn default_search_limit() -> usize {
    DEFAULT_SEARCH_LIMIT
}

const fn default_playlist_limit() -> usize {
    DEFAULT_PLAYLIST_LIMIT
}

const fn default_album_limit() -> usize {
    DEFAULT_ALBUM_LIMIT
}

const fn default_artist_limit() -> usize {
    DEFAULT_ARTIST_LIMIT
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KEY: &str = "1234567890abcdef";
    const TEST_IV: &str = "fedcba0987654321";

    fn with_secrets(mut object: serde_json::Map<String, Value>) -> Value {
        object.entry("streamKey").or_insert_with(|| Value::String(TEST_KEY.into()));
        object.entry("streamIv").or_insert_with(|| Value::String(TEST_IV.into()));
        Value::Object(object)
    }

    fn parse(value: Value) -> Result<(Config, Vec<String>), PluginError> {
        let mut warnings = Vec::new();
        let config = Config::parse_with_warn(value, |message| warnings.push(message.to_owned()))?;
        Ok((config, warnings))
    }

    fn parse_with_secrets(value: Value) -> Result<(Config, Vec<String>), PluginError> {
        let Value::Object(map) = value else {
            panic!("expected JSON object");
        };
        parse(with_secrets(map))
    }

    #[test]
    fn config_requires_sixteen_byte_stream_key_and_iv() {
        let missing = parse(serde_json::json!({})).expect_err("missing streamKey/streamIv");
        assert!(missing.message.contains("invalid gaana config"), "{}", missing.message);

        let bad_key = parse(serde_json::json!({
            "streamKey": "short",
            "streamIv": TEST_IV
        }))
        .expect_err("short streamKey must fail");
        assert!(bad_key.message.contains("streamKey"));

        let bad_iv = parse(serde_json::json!({
            "streamKey": TEST_KEY,
            "streamIv": "short"
        }))
        .expect_err("short streamIv must fail");
        assert!(bad_iv.message.contains("streamIv"));
    }

    #[test]
    fn config_uses_defaults_and_validates_stream_quality() {
        let (cfg, warnings) = parse_with_secrets(serde_json::json!({})).expect("default config");
        assert!(warnings.is_empty());
        assert_eq!(&cfg.stream_key, TEST_KEY.as_bytes());
        assert_eq!(&cfg.stream_iv, TEST_IV.as_bytes());
        assert_eq!(cfg.stream_quality, "high");
        assert_eq!(cfg.search_limit, DEFAULT_SEARCH_LIMIT);
        assert_eq!(cfg.playlist_load_limit, DEFAULT_PLAYLIST_LIMIT);
        assert_eq!(cfg.album_load_limit, DEFAULT_ALBUM_LIMIT);
        assert_eq!(cfg.artist_load_limit, DEFAULT_ARTIST_LIMIT);
        assert_eq!(cfg.api_endpoint(), DEFAULT_API_ENDPOINT);
        assert_eq!(cfg.stream_endpoint(), DEFAULT_STREAM_ENDPOINT);

        for valid in ["high", "medium", "low"] {
            assert!(
                parse_with_secrets(serde_json::json!({ "streamQuality": valid })).is_ok(),
                "quality {valid} should be valid"
            );
        }
        let err = parse_with_secrets(serde_json::json!({ "streamQuality": "lossless" }))
            .expect_err("unknown streamQuality must fail");
        assert!(err.message.contains("streamQuality"));
    }

    #[test]
    fn config_rejects_unknown_keys_and_non_loopback_http_endpoints() {
        assert!(parse_with_secrets(serde_json::json!({ "extra": true })).is_err());

        for ok in [
            "https://api.example.test/apiv2",
            "http://127.0.0.1:8080/apiv2",
            "http://localhost:9000/apiv2",
            "http://[::1]:8080/apiv2",
        ] {
            assert!(
                parse_with_secrets(serde_json::json!({ "apiEndpoint": ok })).is_ok(),
                "{ok} should pass"
            );
        }

        for bad in [
            "http://gaana.com/apiv2",
            "http://example.test/apiv2",
            "http://127.0.0.1.evil.test/apiv2",
            "http://localhost@evil.test/apiv2",
            "ftp://127.0.0.1/apiv2",
        ] {
            assert!(
                parse_with_secrets(serde_json::json!({ "apiEndpoint": bad })).is_err(),
                "{bad} must fail"
            );
        }
    }

    #[test]
    fn config_warns_when_clamping_limits() {
        let (cfg, warnings) = parse_with_secrets(serde_json::json!({
            "searchLimit": 0,
            "playlistLoadLimit": 99_999
        }))
        .expect("clamped config");
        assert_eq!(cfg.search_limit, 1);
        assert_eq!(cfg.playlist_load_limit, MAX_TRACKS);
        assert!(warnings.iter().any(|msg| msg.contains("searchLimit")));
        assert!(warnings.iter().any(|msg| msg.contains("playlistLoadLimit")));
    }

    #[test]
    fn disabled_config_matches_jiosaavn_rule() {
        assert!(Config::enabled(&serde_json::json!({})).unwrap());
        assert!(!Config::enabled(&serde_json::json!({ "enabled": false })).unwrap());
        assert!(Config::enabled(&serde_json::json!({ "enabled": "yes" })).is_err());
    }
}
