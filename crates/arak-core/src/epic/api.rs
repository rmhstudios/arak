//! Epic's account and store services, spoken to directly.
//!
//! These are the services Epic's own launcher uses. The client id and secret
//! are the launcher's public ones, the same every third-party client uses.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use anyhow::{Context as _, bail, ensure};

const CLIENT_ID: &str = "34a02cf8f4414e29b15921876da36f9a";
const CLIENT_SECRET: &str = "daafbccc737745039dffe53d94fc76cf";
const USER_AGENT: &str =
    "UELauncher/11.0.1-14907503+++Portal+Release-Live Windows/10.0.19041.1.256.64bit";
const ACCOUNT: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api";
const LAUNCHER: &str = "https://launcher-public-service-prod06.ol.epicgames.com/launcher/api";
const CATALOG: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api";
const COMMERCE: &str = "https://ecommerceintegration-public-service-ecomprod02.ol.epicgames.com/ecommerceintegration/api";

/// Where a person signs in. The page ends on JSON holding a one-time code.
pub fn login_url() -> String {
    format!(
        "https://www.epicgames.com/id/login?redirectUrl=https%3A%2F%2Fwww.epicgames.com%2Fid%2Fapi%2Fredirect%3FclientId%3D{CLIENT_ID}%26responseType%3Dcode"
    )
}

/// Finds the code in what someone pasted: the bare code, the page's JSON, or
/// a redirect address with `code=`.
pub fn find_code(text: &str) -> Option<String> {
    let text = text.trim();
    let is_code = |c: &str| c.len() == 32 && c.bytes().all(|b| b.is_ascii_hexdigit());
    if is_code(text) {
        return Some(text.to_owned());
    }
    for mark in ["authorizationCode", "code="] {
        if let Some(i) = text.find(mark) {
            let code: String = text[i + mark.len()..]
                .chars()
                .skip_while(|c| !c.is_ascii_hexdigit())
                .take_while(char::is_ascii_hexdigit)
                .collect();
            if is_code(&code) {
                return Some(code);
            }
        }
    }
    None
}

#[derive(Clone, Debug, Deserialize)]
pub struct Token {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub expires_in: u64,
    #[serde(default)]
    pub account_id: String,
    #[serde(default, rename = "displayName")]
    pub display_name: String,
}

pub enum Grant<'a> {
    Code(&'a str),
    Refresh(&'a str),
    /// No account; enough for public manifests.
    Anonymous,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub app_name: String,
    #[serde(default)]
    pub build_version: String,
    pub catalog_item_id: String,
    pub namespace: String,
}

/// A game in the account's library, as kept in the cache.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    pub app_name: String,
    pub namespace: String,
    pub catalog_id: String,
    pub title: String,
    pub developer: String,
    pub description: String,
    pub version: String,
    pub cover: Option<String>,
    pub hero: Option<String>,
    pub offline: bool,
    pub ownership_token: bool,
    pub extra_arguments: String,
    /// Another launcher that installs and runs it, such as the EA app.
    pub managed_by: Option<String>,
    /// Set on an add-on: the catalogue id of the game it is for.
    #[serde(default)]
    pub dlc_of: Option<String>,
}

impl Game {
    /// Whether this is an add-on for `game` that Arak can download.
    pub fn is_dlc_of(&self, game: &Game) -> bool {
        self.managed_by.is_none()
            && self.namespace == game.namespace
            && self.dlc_of.as_ref() == Some(&game.catalog_id)
    }
}

/// Where a build's manifest and chunks are.
#[derive(Clone, Debug)]
pub struct ManifestSource {
    /// `(manifest URL with its token, base URL for chunks)` per server.
    pub servers: Vec<(String, String)>,
    pub sha1: String,
}

#[derive(Clone)]
pub struct Api {
    pub http: reqwest::Client,
}

async fn json(response: reqwest::Response) -> anyhow::Result<Value> {
    let status = response.status();
    let body = response.bytes().await?;
    let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if !status.is_success() {
        let message = value["errorMessage"]
            .as_str()
            .unwrap_or("no further detail");
        bail!("Epic answered {}: {message}", status.as_u16());
    }
    Ok(value)
}

impl Api {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(std::time::Duration::from_secs(20))
                .read_timeout(std::time::Duration::from_secs(60))
                .build()?,
        })
    }

    pub async fn token(&self, grant: Grant<'_>) -> anyhow::Result<Token> {
        let mut form = vec![("token_type", "eg1")];
        match grant {
            Grant::Code(code) => {
                form.extend([("grant_type", "authorization_code"), ("code", code)])
            }
            Grant::Refresh(token) => {
                form.extend([("grant_type", "refresh_token"), ("refresh_token", token)]);
            }
            Grant::Anonymous => form.push(("grant_type", "client_credentials")),
        }
        let response = self
            .http
            .post(format!("{ACCOUNT}/oauth/token"))
            .basic_auth(CLIENT_ID, Some(CLIENT_SECRET))
            .form(&form)
            .send()
            .await?;
        Ok(serde_json::from_value(json(response).await?)?)
    }

    async fn get(&self, token: &str, url: &str, query: &[(&str, &str)]) -> anyhow::Result<Value> {
        json(
            self.http
                .get(url)
                .bearer_auth(token)
                .query(query)
                .send()
                .await?,
        )
        .await
    }

    /// A one-time code a starting game signs in with.
    pub async fn exchange_code(&self, token: &str) -> anyhow::Result<String> {
        let v = self
            .get(token, &format!("{ACCOUNT}/oauth/exchange"), &[])
            .await?;
        Ok(v["code"].as_str().context("Epic sent no code")?.to_owned())
    }

    /// A signed proof of ownership, which some games read from a file.
    pub async fn ownership_token(
        &self,
        token: &str,
        account: &str,
        game: &Game,
    ) -> anyhow::Result<Vec<u8>> {
        let response = self
            .http
            .post(format!(
                "{COMMERCE}/public/platforms/EPIC/identities/{account}/ownershipToken"
            ))
            .bearer_auth(token)
            .form(&[(
                "nsCatalogItemId",
                format!("{}:{}", game.namespace, game.catalog_id),
            )])
            .send()
            .await?
            .error_for_status()?;
        Ok(response.bytes().await?.to_vec())
    }

    /// Ends the session on Epic's side.
    pub async fn sign_out(&self, token: &str) -> anyhow::Result<()> {
        self.http
            .delete(format!("{ACCOUNT}/oauth/sessions/kill/{token}"))
            .bearer_auth(token)
            .send()
            .await?;
        Ok(())
    }

    /// Everything the account can install on Windows.
    pub async fn assets(&self, token: &str) -> anyhow::Result<Vec<Asset>> {
        let v = self
            .get(
                token,
                &format!("{LAUNCHER}/public/assets/Windows"),
                &[("label", "Live")],
            )
            .await?;
        Ok(serde_json::from_value(v)?)
    }

    /// Title, pictures and traits of an asset; `None` for anything that is
    /// neither a game nor an add-on.
    pub async fn game(&self, token: &str, asset: &Asset) -> anyhow::Result<Option<Game>> {
        let url = format!("{CATALOG}/shared/namespace/{}/bulk/items", asset.namespace);
        let v = self
            .get(
                token,
                &url,
                &[
                    ("id", asset.catalog_item_id.as_str()),
                    ("includeDLCDetails", "true"),
                    ("includeMainGameDetails", "true"),
                    ("country", "US"),
                    ("locale", "en"),
                ],
            )
            .await?;
        Ok(game_from_catalog(asset, &v[&asset.catalog_item_id]))
    }

    pub async fn manifest_source(
        &self,
        token: &str,
        game: &Game,
    ) -> anyhow::Result<ManifestSource> {
        let url = format!(
            "{LAUNCHER}/public/assets/v2/platform/Windows/namespace/{}/catalogItem/{}/app/{}/label/Live",
            game.namespace, game.catalog_id, game.app_name
        );
        source_from(&self.get(token, &url, &[]).await?)
    }

    /// The Epic launcher's own build, which needs no account. For tests.
    pub async fn launcher_source(&self, token: &str) -> anyhow::Result<ManifestSource> {
        let url = format!("{LAUNCHER}/public/assets/v2/platform/Windows/launcher");
        source_from(
            &self
                .get(token, &url, &[("label", "Live-EternalKnight")])
                .await?,
        )
    }

    /// Downloads and checks a manifest: `(raw bytes, server base URLs)`.
    pub async fn manifest(&self, source: &ManifestSource) -> anyhow::Result<Vec<u8>> {
        use sha1::Digest as _;
        let mut last = anyhow::anyhow!("Epic listed no servers");
        for (url, _) in &source.servers {
            let attempt = async {
                let response = self.http.get(url).send().await?.error_for_status()?;
                anyhow::Ok(response.bytes().await?)
            };
            match attempt.await {
                Ok(bytes) => {
                    if !source.sha1.is_empty()
                        && hex::encode(sha1::Sha1::digest(&bytes)) != source.sha1.to_lowercase()
                    {
                        last = anyhow::anyhow!("the manifest failed its checksum");
                        continue;
                    }
                    return Ok(bytes.to_vec());
                }
                Err(e) => last = e,
            }
        }
        Err(last.context("downloading the build manifest"))
    }
}

fn source_from(v: &Value) -> anyhow::Result<ManifestSource> {
    let element = &v["elements"][0];
    let servers: Vec<_> = element["manifests"]
        .as_array()
        .context("Epic has no Windows build of this")?
        .iter()
        .filter_map(|m| {
            let uri = m["uri"].as_str()?;
            if !uri.starts_with("https://") && !uri.starts_with("http://") {
                return None;
            }
            let base = uri.rsplit_once('/')?.0.to_owned();
            let query: Vec<String> = m["queryParams"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|q| {
                    // Values arrive ready to paste into a URL.
                    Some(format!("{}={}", q["name"].as_str()?, q["value"].as_str()?))
                })
                .collect();
            let url = if query.is_empty() {
                uri.to_owned()
            } else {
                format!("{uri}?{}", query.join("&"))
            };
            Some((url, base))
        })
        .collect();
    ensure!(!servers.is_empty(), "Epic listed no servers for this build");
    Ok(ManifestSource {
        servers,
        sha1: element["hash"].as_str().unwrap_or_default().to_owned(),
    })
}

fn game_from_catalog(asset: &Asset, item: &Value) -> Option<Game> {
    let title = item["title"].as_str()?;
    let categories: Vec<&str> = item["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["path"].as_str())
        .collect();
    if categories
        .iter()
        .any(|c| *c == "mods" || c.starts_with("plugins") || *c == "digitalextras")
    {
        return None;
    }
    let attribute = |name: &str| item["customAttributes"][name]["value"].as_str();
    let image = |kinds: &[&str]| {
        let images = item["keyImages"].as_array()?;
        kinds.iter().find_map(|kind| {
            images
                .iter()
                .find(|i| i["type"] == *kind)
                .and_then(|i| i["url"].as_str())
                .filter(|u| u.starts_with("https://"))
                .map(str::to_owned)
        })
    };
    Some(Game {
        app_name: asset.app_name.clone(),
        namespace: asset.namespace.clone(),
        catalog_id: asset.catalog_item_id.clone(),
        title: title.to_owned(),
        developer: item["developer"].as_str().unwrap_or_default().to_owned(),
        description: item["description"].as_str().unwrap_or_default().to_owned(),
        version: asset.build_version.clone(),
        cover: image(&[
            "DieselGameBoxTall",
            "OfferImageTall",
            "DieselStoreFrontTall",
        ]),
        hero: image(&[
            "DieselGameBox",
            "OfferImageWide",
            "DieselStoreFrontWide",
            "Featured",
        ]),
        offline: attribute("CanRunOffline") == Some("true"),
        ownership_token: attribute("OwnershipToken") == Some("true"),
        extra_arguments: attribute("AdditionalCommandline")
            .unwrap_or_default()
            .to_owned(),
        managed_by: attribute("ThirdPartyManagedApp")
            .filter(|v| !v.is_empty())
            .map(str::to_owned),
        dlc_of: item["mainGameItem"]["id"].as_str().map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codes() {
        let code = "0123456789abcdef0123456789abcdef";
        for text in [
            code.to_owned(),
            format!("  {code}\n"),
            format!(
                r#"{{"redirectUrl":"https://localhost/launcher/authorized?code={code}","authorizationCode":"{code}","sid":null}}"#
            ),
            format!("https://localhost/launcher/authorized?code={code}"),
        ] {
            assert_eq!(find_code(&text).as_deref(), Some(code), "{text}");
        }
        assert_eq!(find_code("not a code"), None);
        assert_eq!(find_code(r#"{"authorizationCode":null}"#), None);
    }

    #[test]
    fn sources_keep_their_tokens() {
        let v = json!({"elements": [{"hash": "ab", "manifests": [
            {"uri": "https://a.example/Builds/x/y.manifest", "queryParams": [{"name": "t", "value": "1%2F2"}]},
            {"uri": "ftp://b/y.manifest"}
        ]}]});
        let s = source_from(&v).unwrap();
        assert_eq!(
            s.servers,
            [(
                "https://a.example/Builds/x/y.manifest?t=1%2F2".to_owned(),
                "https://a.example/Builds/x".to_owned()
            )]
        );
        assert!(source_from(&json!({"elements": []})).is_err());
    }

    #[test]
    fn catalogue_items() {
        let asset = Asset {
            app_name: "App".into(),
            build_version: "2".into(),
            catalog_item_id: "id".into(),
            namespace: "ns".into(),
        };
        let item = json!({"title": "Game", "keyImages": [
            {"type": "DieselGameBoxTall", "url": "https://x/t.jpg"}],
            "customAttributes": {"CanRunOffline": {"value": "true"}},
            "categories": [{"path": "games"}]});
        let game = game_from_catalog(&asset, &item).unwrap();
        assert!(game.offline && !game.ownership_token && game.managed_by.is_none());
        assert_eq!(game.cover.as_deref(), Some("https://x/t.jpg"));
        let mut dlc = item.clone();
        dlc["mainGameItem"] = json!({"id": "x"});
        assert_eq!(game.dlc_of, None);
        let dlc = game_from_catalog(&asset, &dlc).unwrap();
        assert_eq!(dlc.dlc_of.as_deref(), Some("x"));
        assert_eq!(game_from_catalog(&asset, &Value::Null), None);
    }
}
