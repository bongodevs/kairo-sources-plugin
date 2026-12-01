#![forbid(unsafe_code)]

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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    jiosaavn: Option<Value>,
}

impl Plugin for SourcesPlugin {
    fn init(&mut self, host: &Host, config: Value) -> Result<Manifest, PluginError> {
        let config: Config = serde_json::from_value(config)
            .map_err(|error| PluginError::common(format!("invalid sources config: {error}")))?;
        self.jiosaavn = match config.jiosaavn {
            Some(config) => jiosaavn::JioSaavn::new(host, config)?,
            None => None,
        };
        let mut manifest = Manifest::new(PLUGIN_NAME, env!("CARGO_PKG_VERSION"));
        if self.jiosaavn.is_some() {
            manifest = manifest.source(jiosaavn::JioSaavn::source());
        }
        host.info("All sources plugin ready");
        Ok(manifest)
    }

    async fn load(&self, host: &Host, request: LoadRequest) -> Result<LoadResult, PluginError> {
        match (request.source.as_str(), &self.jiosaavn) {
            (jiosaavn::SOURCE, Some(source)) => source.load(host, &request.identifier).await,
            _ => Err(unknown_source(&request.source)),
        }
    }

    async fn open(&self, host: &Host, request: OpenRequest) -> Result<Open, PluginError> {
        match (request.source.as_str(), &self.jiosaavn) {
            (jiosaavn::SOURCE, Some(source)) => source.open(host, &request).await,
            _ => Err(unknown_source(&request.source)),
        }
    }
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
    }

    impl MockHost {
        fn new(replies: Vec<(u16, String)>) -> Self {
            Self {
                replies: std::sync::Mutex::new(replies.into()),
                urls: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl kairo_plugin_api::HostService for MockHost {
        fn log(
            &self,
            _level: kairo_plugin_api::LogLevel,
            _message: abi_stable::std_types::RString,
        ) {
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
            self.urls.lock().unwrap().push(req.url);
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
}
