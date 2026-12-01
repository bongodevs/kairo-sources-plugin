use kairo_plugin_api::{Track, TrackInfo};
use serde_json::{Map, Value};

pub(crate) const SOURCE: &str = "gaana";

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn id_value(node: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(field) = node.get(*key) else {
            continue;
        };
        if let Some(text) = non_empty_str(Some(field)) {
            return Some(text);
        }
        if let Some(number) = field.as_i64() {
            return Some(number.to_string());
        }
    }
    None
}

fn duration_ms(node: &Value) -> u64 {
    let Some(field) = node.get("duration") else {
        return 0;
    };
    let secs = field
        .as_u64()
        .or_else(|| field.as_i64().filter(|v| *v >= 0).map(|v| v as u64))
        .or_else(|| field.as_str().and_then(|s| s.trim().parse().ok()))
        .unwrap_or(0);
    secs.saturating_mul(1_000)
}

fn artists(node: &Value) -> String {
    let names: Vec<&str> = node
        .get("artist")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|artist| artist.get("name").and_then(Value::as_str))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() { String::from("Unknown Artist") } else { names.join(", ") }
}

pub(crate) fn artwork(node: &Value) -> Option<String> {
    ["artwork_large", "atw"].into_iter().find_map(|key| non_empty_str(node.get(key)))
}

pub(crate) fn text(node: &Value, key: &str) -> Option<String> {
    non_empty_str(node.get(key))
}

pub(crate) fn parse_track(node: &Value) -> Option<Track> {
    let id = id_value(node, &["track_id", "entity_id"])?;
    let title =
        non_empty_str(node.get("track_title")).or_else(|| non_empty_str(node.get("name")))?;
    let uri = match non_empty_str(node.get("seokey")) {
        Some(seokey) => format!("https://gaana.com/song/{seokey}"),
        None => format!("https://gaana.com/song/{id}"),
    };
    let mut info = TrackInfo::new(id, title, artists(node), SOURCE, duration_ms(node));
    info.uri = Some(uri);
    info.artwork_url = artwork(node);
    info.isrc = non_empty_str(node.get("isrc"));
    Some(Track::new(info))
}

pub(crate) fn parse_tracks(value: Option<&Value>, limit: usize) -> Vec<Track> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(limit)
        .filter_map(parse_track)
        .collect()
}

pub(crate) fn collection_plugin_info(
    url: String,
    artwork_url: Option<String>,
    author: Option<String>,
    total_tracks: usize,
) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(String::from("url"), Value::String(url));
    if let Some(artwork_url) = artwork_url {
        map.insert(String::from("artworkUrl"), Value::String(artwork_url));
    }
    if let Some(author) = author {
        map.insert(String::from("author"), Value::String(author));
    }
    map.insert(String::from("totalTracks"), Value::Number(total_tracks.into()));
    map
}
