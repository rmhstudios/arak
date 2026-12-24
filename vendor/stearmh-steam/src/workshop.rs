//! The Steam Workshop: finding items, subscribing, and planning downloads.

use stearmh_proto as pb;
use stearmh_vdf::KeyValues;

use crate::content::{DepotJob, InstallPlan};
use crate::{Error, SteamClient};

/// How Steam numbers the ways to sort a search.
mod query {
    pub const TREND: u32 = 3;
    pub const TEXT: u32 = 12;
}
/// Mods and the like, but no collections, screenshots or guides.
const ITEMS: u32 = 0;
/// How many Steam returns at once.
const PAGE: u32 = 100;
const RESULT_OK: u32 = 1;

/// One thing in a game's Workshop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub id: u64,
    pub title: String,
    pub size: u64,
    /// When its author last changed it, in Unix time.
    pub updated: u64,
    /// Its files, or 0 for items from before Steam kept them as a depot.
    pub manifest: u64,
    /// Whether it can still be had. Steam keeps subscriptions to things that
    /// were taken down.
    pub available: bool,
}

impl Item {
    fn read(details: pb::PublishedFileDetails) -> Option<Self> {
        Some(Self {
            available: details.result.unwrap_or(RESULT_OK) == RESULT_OK && !details.banned(),
            id: details.publishedfileid.filter(|id| *id != 0)?,
            manifest: details.hcontent_file(),
            size: details.file_size(),
            updated: details.time_updated().into(),
            title: details.title.unwrap_or_default().trim().to_owned(),
        })
    }

    /// What to download to have it.
    pub fn plan(&self, app_id: u32, depot_id: u32) -> InstallPlan {
        InstallPlan {
            app_id,
            name: self.title.clone(),
            install_dir: self.id.to_string(),
            build_id: 0,
            branch: "public".to_owned(),
            depots: vec![DepotJob {
                depot_id,
                key_app_id: app_id,
                manifest_id: self.manifest,
                size: self.size,
                dlc: None,
                on_request: false,
            }],
            launch: Vec::new(),
        }
    }
}

/// The depot that holds the Workshop of a game, or `None` when it has none.
/// Steam marks a Workshop as category 30.
pub fn depot(app_id: u32, app: &KeyValues) -> Option<u32> {
    let own = app
        .u64("depots/workshopdepot")
        .and_then(|id| u32::try_from(id).ok())
        .filter(|id| *id != 0);
    let listed = app.str("common/category/category_30").is_some();
    own.or(listed.then_some(app_id))
}

impl SteamClient {
    /// Everything the account subscribed to for a game.
    pub async fn subscriptions(&self, app_id: u32) -> Result<Vec<Item>, Error> {
        let mut out = Vec::new();
        for page in 1.. {
            let request = pb::CPublishedFileGetUserFilesRequest {
                steamid: Some(self.steam_id().0),
                appid: Some(app_id),
                page: Some(page),
                numperpage: Some(PAGE),
                r#type: Some("mysubscriptions".to_owned()),
                filetype: Some(ITEMS),
                return_vote_data: Some(false),
                return_kv_tags: Some(false),
                return_short_description: Some(false),
                ..Default::default()
            };
            let reply: pb::CPublishedFileGetUserFilesResponse =
                self.call("PublishedFile.GetUserFiles#1", &request).await?;
            let last = reply.publishedfiledetails.is_empty() || page * PAGE >= reply.total();
            out.extend(
                reply
                    .publishedfiledetails
                    .into_iter()
                    .filter_map(Item::read),
            );
            if last {
                break;
            }
        }
        Ok(out)
    }

    /// The best matches in a game's Workshop, or what is popular now.
    pub async fn search_workshop(
        &self,
        app_id: u32,
        text: &str,
        most: u32,
    ) -> Result<Vec<Item>, Error> {
        let text = text.trim();
        let request = pb::CPublishedFileQueryFilesRequest {
            query_type: Some(if text.is_empty() {
                query::TREND
            } else {
                query::TEXT
            }),
            days: text.is_empty().then_some(30),
            search_text: (!text.is_empty()).then(|| text.to_owned()),
            appid: Some(app_id),
            page: Some(1),
            numperpage: Some(most),
            filetype: Some(ITEMS),
            return_details: Some(true),
            ..Default::default()
        };
        let reply: pb::CPublishedFileQueryFilesResponse =
            self.call("PublishedFile.QueryFiles#1", &request).await?;
        let found = reply.publishedfiledetails.into_iter();
        Ok(found
            .filter_map(Item::read)
            .filter(|i| i.available)
            .collect())
    }

    /// Subscribes, along with what the item needs, or ends that.
    pub async fn subscribe(&self, app_id: u32, item: u64, on: bool) -> Result<(), Error> {
        let appid = i32::try_from(app_id).ok();
        if on {
            let request = pb::CPublishedFileSubscribeRequest {
                publishedfileid: Some(item),
                list_type: Some(1),
                appid,
                notify_client: Some(true),
                include_dependencies: Some(true),
            };
            let _: pb::CPublishedFileSubscribeResponse =
                self.call("PublishedFile.Subscribe#1", &request).await?;
        } else {
            let request = pb::CPublishedFileUnsubscribeRequest {
                publishedfileid: Some(item),
                list_type: Some(1),
                appid,
                notify_client: Some(true),
            };
            let _: pb::CPublishedFileUnsubscribeResponse =
                self.call("PublishedFile.Unsubscribe#1", &request).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_depot() {
        let read = |text| stearmh_vdf::parse_text(text).unwrap();
        let listed = read(
            r#""common" { "category" { "category_30" "1" } } "depots" { "workshopdepot" "0" }"#,
        );
        assert_eq!(depot(5, &listed), Some(5));
        let own = read(r#""depots" { "workshopdepot" "7" }"#);
        assert_eq!(depot(5, &own), Some(7));
        assert_eq!(depot(5, &read(r#""common" { "name" "x" }"#)), None);
    }

    #[test]
    fn knows_what_is_gone() {
        let details = pb::PublishedFileDetails {
            publishedfileid: Some(9),
            title: Some(" A mod ".into()),
            hcontent_file: Some(3),
            ..Default::default()
        };
        assert_eq!(Item::read(details.clone()).unwrap().title, "A mod");
        let gone = pb::PublishedFileDetails {
            result: Some(9),
            ..details.clone()
        };
        assert!(!Item::read(gone).unwrap().available);
        let banned = pb::PublishedFileDetails {
            banned: Some(true),
            ..details
        };
        assert!(!Item::read(banned).unwrap().available);
    }

    /// Reads and downloads from a Workshop that Steam opens to anyone.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn workshop_live() {
        let client = SteamClient::connect().await.unwrap();
        client
            .logon(&crate::LogonCredentials::Anonymous)
            .await
            .unwrap();
        let info = client.app_info(&[4000, 250_900, 1_289_310]).await.unwrap();
        let depots = [4000, 250_900, 1_289_310].map(|id| depot(id, &info[&id]));
        assert_eq!(depots, [Some(4000), Some(250_900), None]);

        let found = client.search_workshop(250_900, "external item descriptions", 5);
        assert!(found.await.unwrap().iter().any(|i| i.id == 836_319_872));

        let popular = client.search_workshop(4000, "", 20).await.unwrap();
        let small = popular
            .iter()
            .filter(|i| i.manifest != 0)
            .min_by_key(|i| i.size);
        let plan = small.unwrap().plan(4000, 4000);
        let dir = std::env::temp_dir().join(format!("stearmh-workshop-{}", std::process::id()));
        let (sender, _progress) = tokio::sync::watch::channel(Default::default());
        let got = crate::content::install(&client, &plan, &dir, sender, Default::default()).await;
        let all_there = got.unwrap()[0]
            .files
            .iter()
            .all(|f| dir.join(&f.path).exists());
        let _ = std::fs::remove_dir_all(dir);
        assert!(all_there);
    }
}
