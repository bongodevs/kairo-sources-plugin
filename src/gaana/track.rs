use kairo_plugin_api::{Host, Open, OpenRequest, PluginError};

use super::api;
use super::config::Config;

pub(crate) async fn open(
    host: &Host,
    config: &Config,
    request: &OpenRequest,
) -> Result<Open, PluginError> {
    let info = &request.track.info;
    if info.identifier.trim().is_empty() {
        return Err(PluginError::common("Gaana track is missing an identifier"));
    }
    let url = api::fetch_stream_url(host, config, &info.identifier).await?;
    Ok(Open::Url {
        url,
        headers: api::playback_headers(),
        seekable: Some(true),
        length_ms: (!info.is_stream).then_some(info.length),
        content_type: None,
    })
}
