#![forbid(unsafe_code)]

mod gaana;
mod jiosaavn;

use kairo_plugin_api::{
    Host, LoadRequest, LoadResult, Manifest, Open, OpenRequest, Plugin, PluginError, export_plugin,
};
use serde::Deserialize;
use serde_json::Value;

const PLUGIN_NAME: &str = "sources";

#[derive(Default)]
struct SourcesPlugin {
    jiosaavn: Option<jiosaavn::JioSaavn>,
    gaana: Option<gaana::Gaana>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    jiosaavn: Option<Value>,
    gaana: Option<Value>,
}

impl Plugin for SourcesPlugin {
    fn init(&mut self, host: &Host, config: Value) -> Result<Manifest, PluginError> {
        let config: Config = serde_json::from_value(config)
            .map_err(|error| PluginError::common(format!("invalid sources config: {error}")))?;
        self.jiosaavn = match config.jiosaavn {
            Some(config) => jiosaavn::JioSaavn::new(host, config)?,
            None => None,
        };
        self.gaana = match config.gaana {
            Some(config) => gaana::Gaana::new(host, config)?,
            None => None,
        };
        let mut manifest = Manifest::new(PLUGIN_NAME, env!("CARGO_PKG_VERSION"));
        if self.jiosaavn.is_some() {
            manifest = manifest.source(jiosaavn::JioSaavn::source());
        }
        if self.gaana.is_some() {
            manifest = manifest.source(gaana::Gaana::source());
        }
        host.info("All sources plugin ready");
        Ok(manifest)
    }

    async fn load(&self, host: &Host, request: LoadRequest) -> Result<LoadResult, PluginError> {
        match request.source.as_str() {
            jiosaavn::SOURCE => match &self.jiosaavn {
                Some(source) => source.load(host, &request.identifier).await,
                None => Err(unknown_source(&request.source)),
            },
            gaana::SOURCE => match &self.gaana {
                Some(source) => source.load(host, &request.identifier).await,
                None => Err(unknown_source(&request.source)),
            },
            _ => Err(unknown_source(&request.source)),
        }
    }

    async fn open(&self, host: &Host, request: OpenRequest) -> Result<Open, PluginError> {
        match request.source.as_str() {
            jiosaavn::SOURCE => match &self.jiosaavn {
                Some(source) => source.open(host, &request).await,
                None => Err(unknown_source(&request.source)),
            },
            gaana::SOURCE => match &self.gaana {
                Some(source) => source.open(host, &request).await,
                None => Err(unknown_source(&request.source)),
            },
            _ => Err(unknown_source(&request.source)),
        }
    }
}

pub(crate) fn encode_query(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            _ => {
                encoded.push('%');
                encoded.push(char::from(HEX[usize::from(byte >> 4)]));
                encoded.push(char::from(HEX[usize::from(byte & 0x0F)]));
            }
        }
    }
    encoded
}

fn unknown_source(source: &str) -> PluginError {
    PluginError::common(format!("sources plugin does not provide {source:?}"))
}

export_plugin!(SourcesPlugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_enables_no_sources() {
        let config: Config = serde_json::from_value(serde_json::json!({})).expect("config");
        assert!(config.jiosaavn.is_none());
    }

    #[test]
    fn unknown_sources_are_reported() {
        assert!(unknown_source("missing").message.contains("missing"));
    }

    struct MockHost {
        replies: std::sync::Mutex<std::collections::VecDeque<(u16, String)>>,
        urls: std::sync::Mutex<Vec<String>>,
        requests: std::sync::Mutex<Vec<kairo_plugin_api::HttpRequest>>,
        logs: std::sync::Mutex<Vec<(kairo_plugin_api::LogLevel, String)>>,
    }

    impl MockHost {
        fn new(replies: Vec<(u16, String)>) -> Self {
            Self {
                replies: std::sync::Mutex::new(replies.into()),
                urls: std::sync::Mutex::new(Vec::new()),
                requests: std::sync::Mutex::new(Vec::new()),
                logs: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl kairo_plugin_api::HostService for MockHost {
        fn log(&self, level: kairo_plugin_api::LogLevel, message: abi_stable::std_types::RString) {
            self.logs.lock().unwrap().push((level, message.into_string()));
        }

        fn spawn(&self, _future: kairo_plugin_api::FfiFuture<()>) {}

        fn http(
            &self,
            request: abi_stable::std_types::RString,
        ) -> kairo_plugin_api::FfiFuture<
            abi_stable::std_types::RResult<
                abi_stable::std_types::RString,
                kairo_plugin_api::PluginFailure,
            >,
        > {
            use kairo_plugin_api::FutureExt as _;
            let req: kairo_plugin_api::HttpRequest =
                serde_json::from_str(request.as_str()).expect("http request");
            self.urls.lock().unwrap().push(req.url.clone());
            self.requests.lock().unwrap().push(req);
            let (status, body) = self.replies.lock().unwrap().pop_front().expect("mock reply");
            let resp = kairo_plugin_api::HttpResponse {
                status,
                headers: kairo_plugin_api::Headers::new(),
                body,
            };
            let json = serde_json::to_string(&resp).expect("serialize response");
            async move { abi_stable::std_types::ROk(abi_stable::std_types::RString::from(json)) }
                .into_ffi()
        }
    }

    fn poll_ready<F: std::future::Future>(future: F) -> F::Output {
        let mut pinned = std::pin::pin!(future);
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        match pinned.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => panic!("mock future should complete immediately"),
        }
    }

    struct MockHostShared(std::sync::Arc<MockHost>);

    impl kairo_plugin_api::HostService for MockHostShared {
        fn log(&self, level: kairo_plugin_api::LogLevel, message: abi_stable::std_types::RString) {
            self.0.log(level, message);
        }

        fn spawn(&self, future: kairo_plugin_api::FfiFuture<()>) {
            self.0.spawn(future);
        }

        fn http(
            &self,
            request: abi_stable::std_types::RString,
        ) -> kairo_plugin_api::FfiFuture<
            abi_stable::std_types::RResult<
                abi_stable::std_types::RString,
                kairo_plugin_api::PluginFailure,
            >,
        > {
            self.0.http(request)
        }
    }

    fn run_recommendation_with(
        replies: Vec<(u16, String)>,
    ) -> (Result<LoadResult, kairo_plugin_api::PluginFailure>, Vec<String>) {
        let host_impl = std::sync::Arc::new(MockHost::new(replies));
        let host_box: kairo_plugin_api::HostServiceBox =
            kairo_plugin_api::abi::HostService_TO::from_value(
                MockHostShared(std::sync::Arc::clone(&host_impl)),
                abi_stable::sabi_trait::prelude::TD_Opaque,
            );
        let root = kairo_plugin_api::sdk::root::<SourcesPlugin>();
        let init_json = serde_json::json!({
            "jiosaavn": {
                "secretKey": "12345678",
                "endpoint": "https://api.example.test/api.php",
                "mirror": false
            }
        });
        let abi_stable::std_types::ROk(instance) = (root.create())(
            abi_stable::std_types::RArc::new(host_box),
            init_json.to_string().into(),
        ) else {
            panic!("failed to init SourcesPlugin");
        };
        let req = serde_json::to_string(&LoadRequest {
            source: String::from("jiosaavn"),
            identifier: String::from("jsrec:song-1"),
        })
        .expect("encode request");
        let outcome = match poll_ready(instance.plugin.load(req.into())) {
            abi_stable::std_types::ROk(body) => {
                Ok(serde_json::from_str::<LoadResult>(body.as_str()).expect("decode load result"))
            }
            abi_stable::std_types::RErr(err) => Err(err),
        };
        let urls = host_impl.urls.lock().unwrap().clone();
        (outcome, urls)
    }

    fn fallback_replies(station_replies: Vec<(u16, String)>) -> Vec<(u16, String)> {
        let mut replies = station_replies;
        replies.push((
            200,
            serde_json::json!({"song-1": {"primary_artists_id": "artist-9"}}).to_string(),
        ));
        replies.push((
            200,
            serde_json::json!([{"id": "rec-1", "title": "Fallback Track", "primary_artists": "A", "duration": "45"}]).to_string(),
        ));
        replies
    }

    #[test]
    fn jiosaavn_recommendations_fall_back_on_errored_or_empty_station() {
        // 1. Missing stationid -> fallback
        let (res, urls) = run_recommendation_with(fallback_replies(vec![(200, "{}".into())]));
        assert!(
            matches!(res, Ok(LoadResult::Playlist(p)) if p.tracks.len() == 1 && p.tracks[0].info.title == "Fallback Track"),
            "{urls:?}"
        );

        // 2. webradio.getSong HTTP 500 error -> fallback
        let (res, urls) = run_recommendation_with(fallback_replies(vec![
            (200, serde_json::json!({"stationid": "st-1"}).to_string()),
            (500, "station failed".into()),
        ]));
        assert!(
            matches!(res, Ok(LoadResult::Playlist(ref p)) if p.tracks.len() == 1 && p.tracks[0].info.title == "Fallback Track"),
            "expected fallback on errored getSong, got {res:?} across {urls:?}"
        );

        // 3. webradio.getSong returns empty {} -> fallback
        let (res, urls) = run_recommendation_with(fallback_replies(vec![
            (200, serde_json::json!({"stationid": "st-1"}).to_string()),
            (200, "{}".into()),
        ]));
        assert!(
            matches!(res, Ok(LoadResult::Playlist(ref p)) if p.tracks.len() == 1 && p.tracks[0].info.title == "Fallback Track"),
            "expected fallback on empty getSong, got {res:?} across {urls:?}"
        );
    }

    #[test]
    fn gaana_loads_all_entity_types_and_opens_hls_with_headers() {
        const GAANA_KEY: &[u8; 16] = b"1234567890abcdef";
        const GAANA_IV: &[u8; 16] = b"fedcba0987654321";

        let host_impl = std::sync::Arc::new(MockHost::new(vec![
            (
                200,
                serde_json::json!({
                    "gr": [{ "ty": "Track", "gd": [{ "seokey": "hit-one" }] }]
                })
                .to_string(),
            ),
            (
                200,
                serde_json::json!({
                    "tracks": [{
                        "track_id": "101",
                        "track_title": "Hit One",
                        "seokey": "hit-one",
                        "duration": "180",
                        "artist": [{ "name": "Artist One" }],
                        "atw": "https://img.example.test/101.jpg",
                        "isrc": "IN001"
                    }]
                })
                .to_string(),
            ),
            (
                200,
                serde_json::json!({
                    "data": { "stream_path": crate::gaana::crypto::encrypt_for_test("hls/101/master.m3u8", GAANA_KEY, GAANA_IV) },
                    "api_status": "success"
                })
                .to_string(),
            ),
        ]));
        let host_box: kairo_plugin_api::HostServiceBox =
            kairo_plugin_api::abi::HostService_TO::from_value(
                MockHostShared(std::sync::Arc::clone(&host_impl)),
                abi_stable::sabi_trait::prelude::TD_Opaque,
            );
        let root = kairo_plugin_api::sdk::root::<SourcesPlugin>();
        let init_json = serde_json::json!({
            "gaana": {
                "streamKey": "1234567890abcdef",
                "streamIv": "fedcba0987654321",
                "apiEndpoint": "https://api.example.test/apiv2",
                "streamEndpoint": "https://api.example.test/api/stream-url"
            }
        });
        let abi_stable::std_types::ROk(instance) = (root.create())(
            abi_stable::std_types::RArc::new(host_box),
            init_json.to_string().into(),
        ) else {
            panic!("failed to init SourcesPlugin with gaana");
        };
        let manifest: kairo_plugin_api::Manifest =
            serde_json::from_str(instance.manifest.as_str()).expect("manifest");
        assert!(manifest.sources.iter().any(|s| s.name == "gaana"));

        let req = serde_json::to_string(&LoadRequest {
            source: String::from("gaana"),
            identifier: String::from("gnsearch:hit one"),
        })
        .expect("encode request");
        let abi_stable::std_types::ROk(body) = poll_ready(instance.plugin.load(req.into())) else {
            panic!("gaana search failed");
        };
        let LoadResult::Search(tracks) =
            serde_json::from_str::<LoadResult>(body.as_str()).expect("decode search")
        else {
            panic!("expected search result");
        };
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].info.identifier, "101");

        let open_req = serde_json::to_string(&OpenRequest {
            source: String::from("gaana"),
            track: tracks[0].clone(),
            direct: false,
        })
        .expect("encode open");
        let abi_stable::std_types::ROk(open_body) =
            poll_ready(instance.plugin.open(open_req.into()))
        else {
            panic!("gaana open failed");
        };
        let Open::Url { url, headers, content_type, .. } =
            serde_json::from_str::<Open>(open_body.as_str()).expect("decode open")
        else {
            panic!("expected Open::Url");
        };
        assert_eq!(url, "https://vodhlsgaana-ebw.akamaized.net/hls/101/master.m3u8");
        assert!(headers.contains_key("User-Agent"));
        assert!(headers.contains_key("Origin"));
        assert!(headers.contains_key("Referer"));
        assert_eq!(content_type, None);

        // Also cover song, album, playlist, artist, and decrypt failure over the plugin boundary.
        let sample_track = |id: &str, title: &str| {
            serde_json::json!({
                "track_id": id,
                "track_title": title,
                "seokey": title.to_lowercase().replace(' ', "-"),
                "duration": "120",
                "artist": [{ "name": "Singer" }],
                "artwork_large": "https://img.example.test/art.jpg",
                "isrc": "IN002"
            })
        };
        let host2 = std::sync::Arc::new(MockHost::new(vec![
            (200, serde_json::json!({ "tracks": [sample_track("201", "Song Two")] }).to_string()),
            (
                200,
                serde_json::json!({
                    "album": { "title": "Album Two", "trackcount": 1, "atw": "https://img.example.test/a.jpg", "artist": [{ "name": "Singer" }] },
                    "tracks": [sample_track("202", "Album Song")]
                })
                .to_string(),
            ),
            (
                200,
                serde_json::json!({
                    "playlist": { "title": "List Two", "trackcount": 1, "created_by": "Curator" },
                    "tracks": [sample_track("203", "List Song")]
                })
                .to_string(),
            ),
            (200, serde_json::json!({ "artist": [{ "artist_id": "art-9", "name": "Artist Nine" }] }).to_string()),
            (200, serde_json::json!({ "entities": [sample_track("204", "Top Hit")] }).to_string()),
            (200, serde_json::json!({ "api_status": "success", "data": { "stream_path": "bad-cipher" } }).to_string()),
        ]));
        let host2_box: kairo_plugin_api::HostServiceBox =
            kairo_plugin_api::abi::HostService_TO::from_value(
                MockHostShared(std::sync::Arc::clone(&host2)),
                abi_stable::sabi_trait::prelude::TD_Opaque,
            );
        let abi_stable::std_types::ROk(inst2) = (root.create())(
            abi_stable::std_types::RArc::new(host2_box),
            serde_json::json!({
                "gaana": {
                    "streamKey": "1234567890abcdef",
                    "streamIv": "fedcba0987654321",
                    "apiEndpoint": "http://127.0.0.1:8080/apiv2",
                    "streamEndpoint": "http://127.0.0.1:8080/api/stream-url"
                }
            })
            .to_string()
            .into(),
        ) else {
            panic!("failed to init loopback gaana");
        };

        let load_gaana = |id: &str| -> LoadResult {
            let req = serde_json::to_string(&LoadRequest {
                source: String::from("gaana"),
                identifier: id.into(),
            })
            .unwrap();
            let abi_stable::std_types::ROk(body) = poll_ready(inst2.plugin.load(req.into())) else {
                panic!("load {id} failed");
            };
            serde_json::from_str(body.as_str()).unwrap()
        };

        let LoadResult::Track(song) = load_gaana("https://gaana.com/song/song-two") else {
            panic!("expected song track");
        };
        assert_eq!(song.info.identifier, "201");

        let LoadResult::Playlist(album) = load_gaana("https://www.gaana.com/album/album-two")
        else {
            panic!("expected album playlist");
        };
        assert_eq!(album.name, "Album Two");
        assert_eq!(album.plugin_info.get("author"), Some(&serde_json::json!("Singer")));

        let LoadResult::Playlist(list) = load_gaana("https://gaana.com/playlist/list-two") else {
            panic!("expected playlist");
        };
        assert_eq!(list.name, "List Two");
        assert_eq!(list.plugin_info.get("author"), Some(&serde_json::json!("Curator")));

        let LoadResult::Playlist(artist) = load_gaana("https://gaana.com/artist/artist-nine")
        else {
            panic!("expected artist playlist");
        };
        assert_eq!(artist.name, "Artist Nine's Top Tracks");
        assert_eq!(artist.tracks[0].info.title, "Top Hit");

        assert!(matches!(load_gaana("gnisrc:USRC12345"), LoadResult::Empty(())));

        let bad_open_req = serde_json::to_string(&OpenRequest {
            source: String::from("gaana"),
            track: song,
            direct: false,
        })
        .unwrap();
        let abi_stable::std_types::RErr(err) = poll_ready(inst2.plugin.open(bad_open_req.into()))
        else {
            panic!("expected decrypt error");
        };
        assert_eq!(err.severity, kairo_plugin_api::FailureSeverity::Suspicious);

        // Disabled when config omits gaana section.
        let host3 = std::sync::Arc::new(MockHost::new(Vec::new()));
        let host3_box: kairo_plugin_api::HostServiceBox =
            kairo_plugin_api::abi::HostService_TO::from_value(
                MockHostShared(std::sync::Arc::clone(&host3)),
                abi_stable::sabi_trait::prelude::TD_Opaque,
            );
        let abi_stable::std_types::ROk(inst3) =
            (root.create())(abi_stable::std_types::RArc::new(host3_box), "{}".into())
        else {
            panic!("init empty");
        };
        let inst3_disabled: kairo_plugin_api::Manifest =
            serde_json::from_str(inst3.manifest.as_str()).unwrap();
        assert!(inst3_disabled.sources.is_empty());

        // Host::warn receives limit-clamping warnings during init.
        let host4 = std::sync::Arc::new(MockHost::new(Vec::new()));
        let host4_box: kairo_plugin_api::HostServiceBox =
            kairo_plugin_api::abi::HostService_TO::from_value(
                MockHostShared(std::sync::Arc::clone(&host4)),
                abi_stable::sabi_trait::prelude::TD_Opaque,
            );
        let abi_stable::std_types::ROk(_) = (root.create())(
            abi_stable::std_types::RArc::new(host4_box),
            serde_json::json!({
                "gaana": {
                    "streamKey": "1234567890abcdef",
                    "streamIv": "fedcba0987654321",
                    "searchLimit": 0,
                    "albumLoadLimit": 99_999
                }
            })
            .to_string()
            .into(),
        ) else {
            panic!("init clamped gaana");
        };
        assert!(host4.logs.lock().unwrap().iter().any(|(lvl, msg)| {
            *lvl == kairo_plugin_api::LogLevel::Warn && msg.contains("searchLimit")
        }));
    }
}
