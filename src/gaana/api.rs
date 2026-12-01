use kairo_plugin_api::{Headers, Host, HttpMethod, PluginError};
use serde_json::Value;

use super::config::Config;
use super::crypto;

pub(crate) const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
const ORIGIN: &str = "https://gaana.com";
const REFERER: &str = "https://gaana.com/";

pub(crate) fn playback_headers() -> Headers {
    let mut headers = Headers::new();
    headers.insert(String::from("User-Agent"), String::from(USER_AGENT));
    headers.insert(String::from("Origin"), String::from(ORIGIN));
    headers.insert(String::from("Referer"), String::from(REFERER));
    headers
}

async fn post_json(
    host: &Host,
    url: String,
    accept: &str,
    content_type: Option<&str>,
    body: Option<String>,
) -> Result<Value, PluginError> {
    let mut call = host
        .request(HttpMethod::Post, url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", accept)
        .header("Origin", ORIGIN)
        .header("Referer", REFERER);
    if let Some(content_type) = content_type {
        call = call.header("Content-Type", content_type);
    }
    if let Some(body) = body {
        call = call.body(body);
    }
    call.json().await
}

pub(crate) async fn get_detail(
    host: &Host,
    config: &Config,
    kind: &str,
    value: &str,
) -> Result<Value, PluginError> {
    let key = if !value.is_empty() && value.chars().all(|ch| ch.is_ascii_digit()) {
        "id"
    } else {
        "seokey"
    };
    let base = config.api_endpoint();
    let sep = if base.contains('?') { '&' } else { '?' };
    let url = format!(
        "{base}{sep}type={}&{key}={}",
        crate::encode_query(kind),
        crate::encode_query(value)
    );
    post_json(host, url, "application/json, text/plain, */*", None, Some(String::new())).await
}

pub(crate) async fn get_artist_tracks(
    host: &Host,
    config: &Config,
    artist_id: &str,
    limit: usize,
) -> Result<Value, PluginError> {
    let base = config.api_endpoint();
    let sep = if base.contains('?') { '&' } else { '?' };
    let url = format!(
        "{base}{sep}type=artistTrackList&id={}&page=0&order=0&sortBy=popularity&limit={limit}",
        crate::encode_query(artist_id)
    );
    post_json(host, url, "application/json, text/plain, */*", None, Some(String::new())).await
}

pub(crate) async fn search(
    host: &Host,
    config: &Config,
    query: &str,
) -> Result<Value, PluginError> {
    let base = config.api_endpoint();
    let sep = if base.contains('?') { '&' } else { '?' };
    let url = format!(
        "{base}{sep}type=search&secType=track&keyword={}&country=IN&page=0",
        crate::encode_query(query)
    );
    post_json(host, url, "application/json, text/plain, */*", None, Some(String::new())).await
}

pub(crate) async fn fetch_stream_url(
    host: &Host,
    config: &Config,
    track_id: &str,
) -> Result<String, PluginError> {
    let body = format!(
        "quality={}&track_id={}&stream_format=mp4",
        crate::encode_query(&config.stream_quality),
        crate::encode_query(track_id)
    );
    let json = post_json(
        host,
        config.stream_endpoint().to_owned(),
        "application/json",
        Some("application/x-www-form-urlencoded"),
        Some(body),
    )
    .await?;

    let status = json.get("api_status").and_then(Value::as_str);
    if status != Some("success") {
        return Err(PluginError::common("Gaana returned no playable stream URL"));
    }
    let encrypted = json
        .get("data")
        .and_then(|data| data.get("stream_path"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| PluginError::common("Gaana returned an empty stream path"))?;
    crypto::decrypt_stream_path(encrypted, &config.stream_key, &config.stream_iv)
}
