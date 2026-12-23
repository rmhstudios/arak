//! Connection-manager discovery through `ISteamDirectory`.

use serde::Deserialize;

use crate::Error;

/// A CM server endpoint.
#[derive(Debug, Clone, PartialEq)]
pub struct CmServer {
    pub endpoint: String,
    pub load: f32,
    pub datacenter: String,
}

#[derive(Deserialize)]
struct Envelope {
    response: Inner,
}

#[derive(Deserialize)]
struct Inner {
    #[serde(default)]
    serverlist: Vec<Entry>,
    #[serde(default)]
    success: bool,
}

#[derive(Deserialize)]
struct Entry {
    endpoint: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    load: f32,
    #[serde(default)]
    dc: String,
}

/// Fetches WebSocket CM servers for `cell_id`, best (least loaded) first.
pub async fn websocket_servers(
    http: &reqwest::Client,
    cell_id: u32,
) -> Result<Vec<CmServer>, Error> {
    let resp: Envelope = http
        .get("https://api.steampowered.com/ISteamDirectory/GetCMListForConnect/v1/")
        .query(&[
            ("cellid", cell_id.to_string()),
            ("cmtype", "websockets".into()),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if !resp.response.success && resp.response.serverlist.is_empty() {
        return Err(Error::Protocol("CM directory returned no servers".into()));
    }
    let mut servers: Vec<CmServer> = resp
        .response
        .serverlist
        .into_iter()
        .filter(|e| e.kind == "websockets")
        .map(|e| CmServer {
            endpoint: e.endpoint,
            load: e.load,
            datacenter: e.dc,
        })
        .collect();
    servers.sort_by(|a, b| a.load.total_cmp(&b.load));
    Ok(servers)
}
