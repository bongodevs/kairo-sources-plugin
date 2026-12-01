use std::sync::LazyLock;

use kairo_plugin_api::{Host, LoadResult, Open, OpenRequest, Playlist, PluginError, Source, Track};
use regex::Regex;
use serde_json::Value;

use super::api;
use super::config::Config;
use super::model::{self, SOURCE};
use super::track;

const SEARCH_PREFIX: &str = "gnsearch:";
static ITEM_URL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^https?://(?:www\.)?gaana\.com/(song|album|playlist|artist)/([A-Za-z0-9-]+)(?:[?#].*)?$",
    )
    .ok()
});

pub(crate) struct Gaana {
    config: Config,
}

impl Gaana {
    pub(crate) fn new(host: &Host, config: Value) -> Result<Option<Self>, PluginError> {
        if !Config::enabled(&config)? {
            host.debug("gaana source disabled");
            return Ok(None);
        }
        host.info("loading gaana source");
        let config = Config::parse(host, config)?;
        Ok(Some(Self { config }))
    }

    pub(crate) fn source() -> Source {
        Source::new(SOURCE).prefix(SEARCH_PREFIX.trim_end_matches(':')).host("gaana.com")
    }

    pub(crate) async fn load(
        &self,
        host: &Host,
        identifier: &str,
    ) -> Result<LoadResult, PluginError> {
        let Some(route) = route(identifier) else {
            return Ok(LoadResult::empty());
        };
        match route {
            Route::Search(query) => search(host, &self.config, &query).await,
            Route::Song(id) => song(host, &self.config, &id).await,
            Route::Album(id) => album(host, &self.config, &id).await,
            Route::Playlist(id) => playlist(host, &self.config, &id).await,
            Route::Artist(id) => artist(host, &self.config, &id).await,
        }
    }

    pub(crate) async fn open(
        &self,
        host: &Host,
        request: &OpenRequest,
    ) -> Result<Open, PluginError> {
        track::open(host, &self.config, request).await
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Search(String),
    Song(String),
    Album(String),
    Playlist(String),
    Artist(String),
}

fn route(identifier: &str) -> Option<Route> {
    if let Some(query) = identifier.strip_prefix(SEARCH_PREFIX) {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(Route::Search(trimmed.to_owned()));
    }
    let captures = ITEM_URL.as_ref()?.captures(identifier)?;
    let kind = captures.get(1)?.as_str();
    let id = captures.get(2)?.as_str().to_owned();
    match kind {
        "song" => Some(Route::Song(id)),
        "album" => Some(Route::Album(id)),
        "playlist" => Some(Route::Playlist(id)),
        "artist" => Some(Route::Artist(id)),
        _ => None,
    }
}

async fn load_one_song(
    host: &Host,
    config: &Config,
    id: &str,
) -> Result<Option<Track>, PluginError> {
    let json = api::get_detail(host, config, "songDetail", id).await?;
    let first = json.get("tracks").and_then(Value::as_array).and_then(|tracks| tracks.first());
    Ok(first.and_then(model::parse_track))
}

async fn song(host: &Host, config: &Config, id: &str) -> Result<LoadResult, PluginError> {
    Ok(match load_one_song(host, config, id).await? {
        Some(track) => LoadResult::Track(track),
        None => LoadResult::empty(),
    })
}

async fn album(host: &Host, config: &Config, id: &str) -> Result<LoadResult, PluginError> {
    let json = api::get_detail(host, config, "albumDetail", id).await?;
    let tracks = model::parse_tracks(json.get("tracks"), config.album_load_limit);
    if tracks.is_empty() {
        return Ok(LoadResult::empty());
    }
    let album = json.get("album").unwrap_or(&Value::Null);
    let name = model::text(album, "title").unwrap_or_else(|| String::from("Unknown Album"));
    let author = album
        .get("artist")
        .and_then(Value::as_array)
        .and_then(|artists| artists.first())
        .and_then(|first| model::text(first, "name"));
    let total = album
        .get("trackcount")
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or(tracks.len());
    let plugin_info = model::collection_plugin_info(
        format!("https://gaana.com/album/{id}"),
        model::artwork(album),
        author,
        total,
    );
    Ok(LoadResult::Playlist(Playlist::new(name, tracks).plugin_info(plugin_info)))
}

async fn playlist(host: &Host, config: &Config, id: &str) -> Result<LoadResult, PluginError> {
    let json = api::get_detail(host, config, "playlistDetail", id).await?;
    let tracks = model::parse_tracks(json.get("tracks"), config.playlist_load_limit);
    if tracks.is_empty() {
        return Ok(LoadResult::empty());
    }
    let list = json.get("playlist").unwrap_or(&Value::Null);
    let name = model::text(list, "title").unwrap_or_else(|| String::from("Unknown Playlist"));
    let total = list
        .get("trackcount")
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or(tracks.len());
    let plugin_info = model::collection_plugin_info(
        format!("https://gaana.com/playlist/{id}"),
        model::artwork(list),
        model::text(list, "created_by"),
        total,
    );
    Ok(LoadResult::Playlist(Playlist::new(name, tracks).plugin_info(plugin_info)))
}

async fn artist(host: &Host, config: &Config, id: &str) -> Result<LoadResult, PluginError> {
    let detail = api::get_detail(host, config, "artistDetail", id).await?;
    let Some(artist_data) =
        detail.get("artist").and_then(Value::as_array).and_then(|artists| artists.first())
    else {
        return Ok(LoadResult::empty());
    };
    let Some(artist_id) = model::text(artist_data, "artist_id") else {
        return Ok(LoadResult::empty());
    };

    let tracks_json =
        api::get_artist_tracks(host, config, &artist_id, config.artist_load_limit).await?;
    let array = tracks_json
        .get("tracks")
        .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
        .or_else(|| tracks_json.get("entities"));
    let tracks = model::parse_tracks(array, config.artist_load_limit);
    if tracks.is_empty() {
        return Ok(LoadResult::empty());
    }

    let name = model::text(artist_data, "name").unwrap_or_else(|| String::from("Unknown Artist"));
    let plugin_info = model::collection_plugin_info(
        format!("https://gaana.com/artist/{id}"),
        model::artwork(artist_data),
        Some(name.clone()),
        tracks.len(),
    );
    Ok(LoadResult::Playlist(
        Playlist::new(format!("{name}'s Top Tracks"), tracks).plugin_info(plugin_info),
    ))
}

async fn search(host: &Host, config: &Config, query: &str) -> Result<LoadResult, PluginError> {
    let json = api::search(host, config, query).await?;
    let Some(group) = json.get("gr").and_then(Value::as_array).and_then(|groups| {
        groups.iter().find(|group| group.get("ty").and_then(Value::as_str) == Some("Track"))
    }) else {
        return Ok(LoadResult::empty());
    };

    let Some(items) = group.get("gd").and_then(Value::as_array) else {
        return Ok(LoadResult::empty());
    };

    let mut tracks = Vec::new();
    for item in items {
        if tracks.len() >= config.search_limit {
            break;
        }
        let Some(hit_id) = model::text(item, "seokey").or_else(|| model::text(item, "id")) else {
            continue;
        };
        if let Ok(Some(track)) = load_one_song(host, config, &hit_id).await {
            tracks.push(track);
        }
    }

    if tracks.is_empty() {
        return Ok(LoadResult::empty());
    }
    Ok(LoadResult::Search(tracks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_and_routes_enforce_anchored_restricted_ids_and_omit_isrc() {
        let source = Gaana::source();
        assert_eq!(source.name, "gaana");
        assert_eq!(source.prefixes, ["gnsearch"]);
        assert_eq!(source.hosts, ["gaana.com"]);

        assert_eq!(route("gnsearch:kesariya"), Some(Route::Search("kesariya".into())));
        assert_eq!(route("gnsearch:   "), None);
        assert_eq!(route("gnisrc:USRC17607839"), None);
        assert_eq!(
            route("https://gaana.com/song/some-song-1"),
            Some(Route::Song("some-song-1".into()))
        );
        assert_eq!(
            route("https://www.gaana.com/album/album-1?foo=bar"),
            Some(Route::Album("album-1".into()))
        );
        assert_eq!(
            route("https://gaana.com/playlist/weekly-top#frag"),
            Some(Route::Playlist("weekly-top".into()))
        );
        assert_eq!(
            route("https://gaana.com/artist/some-artist"),
            Some(Route::Artist("some-artist".into()))
        );

        for invalid in [
            "prefix https://gaana.com/song/valid-id",
            "https://gaana.com/song/valid-id/extra",
            "https://gaana.com/song/bad_underscore",
            "https://gaana.com/song/bad.dot",
            "https://evil.gaana.com/song/valid-id",
            "https://example.test/song/valid-id",
        ] {
            assert_eq!(route(invalid), None, "expected None for {invalid:?}");
        }
    }
}
