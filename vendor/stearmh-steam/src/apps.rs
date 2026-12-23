//! Game library and product information (PICS).

use std::collections::{HashMap, HashSet};
use std::io::Read;

use sha1::{Digest, Sha1};
use stearmh_proto as pb;
use stearmh_proto::EMsg;
use stearmh_vdf::KeyValues;

use crate::packet::ProtoPacket;
use crate::{Error, SteamClient, SteamId, net};

/// A game in the user's library.
#[derive(Debug, Clone, Default)]
pub struct OwnedGame {
    pub app_id: u32,
    pub name: String,
    pub sort_as: String,
    /// Minutes played, all time.
    pub playtime_forever: u32,
    /// Minutes played in the last two weeks.
    pub playtime_2weeks: u32,
    /// Unix time of last play session (0 if never).
    pub last_played: u32,
    pub icon_hash: String,
    pub has_workshop: bool,
    pub has_market: bool,
    pub has_dlc: bool,
    pub has_community_stats: bool,
    pub family_shared: bool,
}

impl OwnedGame {
    pub fn icon_url(&self) -> Option<String> {
        (!self.icon_hash.is_empty()).then(|| {
            format!(
                "https://media.steampowered.com/steamcommunity/public/images/apps/{}/{}.jpg",
                self.app_id, self.icon_hash
            )
        })
    }
}

/// Standard artwork URLs for an app on Steam's public CDN.
pub mod art {
    const CDN: &str = "https://cdn.cloudflare.steamstatic.com/steam/apps";

    pub fn capsule_portrait(app_id: u32) -> String {
        format!("{CDN}/{app_id}/library_600x900.jpg")
    }
    pub fn header(app_id: u32) -> String {
        format!("{CDN}/{app_id}/header.jpg")
    }
    pub fn hero(app_id: u32) -> String {
        format!("{CDN}/{app_id}/library_hero.jpg")
    }
    pub fn logo(app_id: u32) -> String {
        format!("{CDN}/{app_id}/logo.png")
    }
    pub fn capsule_small(app_id: u32) -> String {
        format!("{CDN}/{app_id}/capsule_231x87.jpg")
    }
}

impl SteamClient {
    /// Lists the games owned by `steam_id` (including family-shared and played free games).
    pub async fn owned_games(&self, steam_id: SteamId) -> Result<Vec<OwnedGame>, Error> {
        let req = pb::CPlayerGetOwnedGamesRequest {
            steamid: Some(steam_id.0),
            include_appinfo: Some(true),
            include_played_free_games: Some(true),
            include_free_sub: Some(true),
            include_extended_appinfo: Some(true),
            include_family_licenses: Some(true),
            skip_unvetted_apps: Some(false),
            language: Some("english".into()),
            ..Default::default()
        };
        let resp: pb::CPlayerGetOwnedGamesResponse =
            self.call("Player.GetOwnedGames#1", &req).await?;
        let mut games: Vec<OwnedGame> = resp
            .games
            .into_iter()
            .map(|g| OwnedGame {
                app_id: g.appid.unwrap_or_default() as u32,
                name: g.name.unwrap_or_default(),
                sort_as: g.sort_as.unwrap_or_default(),
                playtime_forever: g.playtime_forever.unwrap_or_default().max(0) as u32,
                playtime_2weeks: g.playtime_2weeks.unwrap_or_default().max(0) as u32,
                last_played: g.rtime_last_played.unwrap_or_default(),
                icon_hash: g.img_icon_url.unwrap_or_default(),
                has_workshop: g.has_workshop.unwrap_or(false),
                has_market: g.has_market.unwrap_or(false),
                has_dlc: g.has_dlc.unwrap_or(false),
                has_community_stats: g.has_community_visible_stats.unwrap_or(false),
                family_shared: g.family_shared.unwrap_or(false),
            })
            .collect();
        games.sort_by_cached_key(|g| {
            let key = if g.sort_as.is_empty() {
                &g.name
            } else {
                &g.sort_as
            };
            key.to_lowercase()
        });
        Ok(games)
    }

    /// Requests PICS access tokens for apps/packages. Returns (app tokens, package tokens).
    pub async fn pics_access_tokens(
        &self,
        apps: &[u32],
        packages: &[u32],
    ) -> Result<(HashMap<u32, u64>, HashMap<u32, u64>), Error> {
        let req = pb::CMsgClientPicsAccessTokenRequest {
            appids: apps.to_vec(),
            packageids: packages.to_vec(),
        };
        let resp: pb::CMsgClientPicsAccessTokenResponse = self
            .send_job(ProtoPacket::new(
                EMsg::KEMsgClientPicsAccessTokenRequest,
                &req,
            ))
            .await?
            .decode()?;
        let apps = resp
            .app_access_tokens
            .iter()
            .map(|t| {
                (
                    t.appid.unwrap_or_default(),
                    t.access_token.unwrap_or_default(),
                )
            })
            .collect();
        let pkgs = resp
            .package_access_tokens
            .iter()
            .map(|t| {
                (
                    t.packageid.unwrap_or_default(),
                    t.access_token.unwrap_or_default(),
                )
            })
            .collect();
        Ok((apps, pkgs))
    }

    /// Fetches full product info for apps, keyed by app id. The value is the
    /// app's KeyValues object (the contents of the `appinfo` root).
    pub async fn app_info(&self, app_ids: &[u32]) -> Result<HashMap<u32, KeyValues>, Error> {
        if app_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let (tokens, _) = self.pics_access_tokens(app_ids, &[]).await?;
        let req = pb::CMsgClientPicsProductInfoRequest {
            apps: app_ids
                .iter()
                .map(|&id| pb::c_msg_client_pics_product_info_request::AppInfo {
                    appid: Some(id),
                    access_token: tokens.get(&id).copied(),
                    only_public_obsolete: None,
                })
                .collect(),
            meta_data_only: Some(false),
            ..Default::default()
        };
        let parts = self
            .send_job_multi(
                ProtoPacket::new(EMsg::KEMsgClientPicsProductInfoRequest, &req),
                |p| {
                    p.decode::<pb::CMsgClientPicsProductInfoResponse>()
                        .map(|r| !r.response_pending.unwrap_or(false))
                        .unwrap_or(true)
                },
            )
            .await?;

        let mut out = HashMap::new();
        for part in parts {
            let resp: pb::CMsgClientPicsProductInfoResponse = part.decode()?;
            for app in resp.apps {
                let id = app.appid.unwrap_or_default();
                let text = match app.buffer.filter(|b| !b.is_empty()) {
                    Some(buf) => buf,
                    None => match (&resp.http_host, &app.sha) {
                        (Some(host), Some(sha)) => fetch_appinfo_http(host, id, sha).await?,
                        _ => continue,
                    },
                };
                let text = String::from_utf8_lossy(&text);
                let kv = stearmh_vdf::parse_text(&text)?;
                let root = kv.obj("appinfo").cloned().unwrap_or(kv);
                out.insert(id, root);
            }
        }
        Ok(out)
    }

    /// Fetches package (license) info, keyed by package id.
    pub async fn package_info(
        &self,
        packages: &[(u32, u64)],
    ) -> Result<HashMap<u32, KeyValues>, Error> {
        if packages.is_empty() {
            return Ok(HashMap::new());
        }
        let req = pb::CMsgClientPicsProductInfoRequest {
            packages: packages
                .iter()
                .map(
                    |&(id, token)| pb::c_msg_client_pics_product_info_request::PackageInfo {
                        packageid: Some(id),
                        access_token: Some(token),
                    },
                )
                .collect(),
            meta_data_only: Some(false),
            ..Default::default()
        };
        let parts = self
            .send_job_multi(
                ProtoPacket::new(EMsg::KEMsgClientPicsProductInfoRequest, &req),
                |p| {
                    p.decode::<pb::CMsgClientPicsProductInfoResponse>()
                        .map(|r| !r.response_pending.unwrap_or(false))
                        .unwrap_or(true)
                },
            )
            .await?;
        let mut out = HashMap::new();
        for part in parts {
            let resp: pb::CMsgClientPicsProductInfoResponse = part.decode()?;
            for pkg in resp.packages {
                let id = pkg.packageid.unwrap_or_default();
                let Some(buf) = pkg.buffer.filter(|b| b.len() > 4) else {
                    continue;
                };
                // Binary KV prefixed by the package id.
                let kv = stearmh_vdf::parse_binary(&buf[4..])?;
                let first = kv.iter().next().and_then(|(_, v)| v.as_object()).cloned();
                let root = first.unwrap_or(kv);
                out.insert(id, root);
            }
        }
        Ok(out)
    }

    /// Every app and DLC in these packages.
    pub async fn apps_in(&self, licenses: &[crate::License]) -> Result<HashSet<u32>, Error> {
        let packages: Vec<(u32, u64)> = licenses
            .iter()
            .map(|l| (l.package_id, l.access_token))
            .collect();
        let mut out = HashSet::new();
        for part in packages.chunks(250) {
            for package in self.package_info(part).await?.into_values() {
                let apps = package.obj("appids").into_iter().flat_map(KeyValues::iter);
                out.extend(apps.filter_map(|(_, id)| u32::try_from(id.as_u64()?).ok()));
            }
        }
        Ok(out)
    }

    /// Asks Steam for the decryption key of a depot the account owns.
    pub async fn depot_key(&self, app_id: u32, depot_id: u32) -> Result<[u8; 32], Error> {
        let req = pb::CMsgClientGetDepotDecryptionKey {
            depot_id: Some(depot_id),
            app_id: Some(app_id),
        };
        let resp: pb::CMsgClientGetDepotDecryptionKeyResponse = self
            .send_job(ProtoPacket::new(
                EMsg::KEMsgClientGetDepotDecryptionKey,
                &req,
            ))
            .await?
            .decode()?;
        let result = crate::EResult::from(resp.eresult.unwrap_or(2));
        if !result.is_ok() {
            return Err(Error::Service {
                method: "GetDepotDecryptionKey".into(),
                result,
                message: String::new(),
            });
        }
        resp.depot_encryption_key
            .as_deref()
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
            .ok_or_else(|| Error::Protocol("depot key has wrong length".into()))
    }

    /// Requests a free license for a free-to-play app ("Play Game" on a free store page).
    pub async fn request_free_license(&self, app_ids: &[u32]) -> Result<Vec<u32>, Error> {
        let req = pb::CMsgClientRequestFreeLicense {
            appids: app_ids.to_vec(),
        };
        let resp: pb::CMsgClientRequestFreeLicenseResponse = self
            .send_job(ProtoPacket::new(EMsg::KEMsgClientRequestFreeLicense, &req))
            .await?
            .decode()?;
        Ok(resp.granted_appids)
    }

    /// Tells Steam which games are running (drives "In-Game" status and playtime).
    pub fn set_games_played(&self, app_ids: &[u32]) -> Result<(), Error> {
        let req = pb::CMsgClientGamesPlayed {
            games_played: app_ids
                .iter()
                .map(|&id| pb::c_msg_client_games_played::GamePlayed {
                    game_id: Some(u64::from(id)),
                    ..Default::default()
                })
                .collect(),
            client_os_type: Some(crate::enums::EOSType::current().value() as u32),
            ..Default::default()
        };
        self.send(ProtoPacket::new(
            EMsg::KEMsgClientGamesPlayedWithDataBlob,
            &req,
        ))
    }
}

async fn fetch_appinfo_http(host: &str, app_id: u32, sha: &[u8]) -> Result<Vec<u8>, Error> {
    let url = format!(
        "https://{host}/appinfo/{app_id}/sha/{}.txt.gz",
        hex::encode(sha)
    );
    let gz = net::http_client()?
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let mut text = Vec::new();
    flate2::read::GzDecoder::new(&gz[..])
        .take(64 * 1024 * 1024)
        .read_to_end(&mut text)?;
    if Sha1::digest(&text).as_slice() != sha {
        return Err(Error::Protocol("app info failed integrity check".into()));
    }
    Ok(text)
}
