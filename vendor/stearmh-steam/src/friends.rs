//! Friends, presence and one-to-one chat.

use stearmh_proto as pb;
use stearmh_proto::EMsg;

use crate::enums::{EChatEntryType, EPersonaState, EResult, persona_flags};
use crate::packet::ProtoPacket;
use crate::{Error, SteamClient, SteamId};

/// A chat message from history.
#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub from: SteamId,
    pub message: String,
    pub timestamp: u32,
    pub ordinal: u32,
}

impl SteamClient {
    /// Sets our online status (Online, Away, Invisible…).
    pub fn set_persona_state(&self, state: EPersonaState) -> Result<(), Error> {
        let req = pb::CMsgClientChangeStatus {
            persona_state: Some(u32::from(state)),
            persona_set_by_user: Some(true),
            need_persona_response: Some(true),
            ..Default::default()
        };
        self.send(ProtoPacket::new(EMsg::KEMsgClientChangeStatus, &req))
    }

    /// Changes our display name.
    pub fn set_persona_name(&self, name: &str) -> Result<(), Error> {
        let req = pb::CMsgClientChangeStatus {
            player_name: Some(name.to_owned()),
            persona_set_by_user: Some(true),
            ..Default::default()
        };
        self.send(ProtoPacket::new(EMsg::KEMsgClientChangeStatus, &req))
    }

    /// Requests presence for the given users; answers arrive as [`crate::Event::Personas`].
    pub fn request_personas(&self, ids: &[SteamId]) -> Result<(), Error> {
        for chunk in ids.chunks(100) {
            let req = pb::CMsgClientRequestFriendData {
                persona_state_requested: Some(persona_flags::DEFAULT),
                friends: chunk.iter().map(|s| s.0).collect(),
            };
            self.send(ProtoPacket::new(EMsg::KEMsgClientRequestFriendData, &req))?;
        }
        Ok(())
    }

    /// Sends a chat message to a friend.
    pub async fn send_chat_message(&self, to: SteamId, message: &str) -> Result<u32, Error> {
        let req = pb::CFriendMessagesSendMessageRequest {
            steamid: Some(to.0),
            chat_entry_type: Some(i32::from(EChatEntryType::ChatMsg)),
            message: Some(message.to_owned()),
            contains_bbcode: Some(true),
            echo_to_sender: Some(true),
            ..Default::default()
        };
        let resp: pb::CFriendMessagesSendMessageResponse =
            self.call("FriendMessages.SendMessage#1", &req).await?;
        Ok(resp.server_timestamp.unwrap_or_default())
    }

    /// Sends a "typing…" notification.
    pub async fn send_typing(&self, to: SteamId) -> Result<(), Error> {
        let req = pb::CFriendMessagesSendMessageRequest {
            steamid: Some(to.0),
            chat_entry_type: Some(i32::from(EChatEntryType::Typing)),
            ..Default::default()
        };
        let _: pb::CFriendMessagesSendMessageResponse =
            self.call("FriendMessages.SendMessage#1", &req).await?;
        Ok(())
    }

    /// Marks a conversation as read.
    pub fn ack_chat(&self, friend: SteamId, timestamp: u32) -> Result<(), Error> {
        let req = pb::CFriendMessagesAckMessageNotification {
            steamid_partner: Some(friend.0),
            timestamp: Some(timestamp),
        };
        self.notify("FriendMessages.AckMessage#1", &req)
    }

    /// Loads recent one-to-one chat history with `friend` (oldest first).
    pub async fn chat_history(
        &self,
        friend: SteamId,
        count: u32,
    ) -> Result<Vec<ChatMessage>, Error> {
        let me = self.steam_id();
        let req = pb::CFriendMessagesGetRecentMessagesRequest {
            steamid1: Some(me.0),
            steamid2: Some(friend.0),
            count: Some(count),
            most_recent_conversation: Some(false),
            bbcode_format: Some(false),
            ..Default::default()
        };
        let resp: pb::CFriendMessagesGetRecentMessagesResponse = self
            .call("FriendMessages.GetRecentMessages#1", &req)
            .await?;
        let mut out: Vec<ChatMessage> = resp
            .messages
            .into_iter()
            .map(|m| ChatMessage {
                from: SteamId::individual(m.accountid.unwrap_or_default()),
                message: m.message.unwrap_or_default(),
                timestamp: m.timestamp.unwrap_or_default(),
                ordinal: m.ordinal.unwrap_or_default(),
            })
            .collect();
        out.sort_by_key(|m| (m.timestamp, m.ordinal));
        Ok(out)
    }

    /// Sends (or accepts) a friend request.
    pub async fn add_friend(&self, id: SteamId) -> Result<(), Error> {
        let req = pb::CMsgClientAddFriend {
            steamid_to_add: Some(id.0),
            ..Default::default()
        };
        let resp: pb::CMsgClientAddFriendResponse = self
            .send_job(ProtoPacket::new(EMsg::KEMsgClientAddFriend, &req))
            .await?
            .decode()?;
        let result = EResult::from(resp.eresult.unwrap_or(2));
        if result.is_ok() {
            Ok(())
        } else {
            Err(Error::Service {
                method: "AddFriend".into(),
                result,
                message: String::new(),
            })
        }
    }

    /// Removes a friend (or declines a request).
    pub fn remove_friend(&self, id: SteamId) -> Result<(), Error> {
        self.send(ProtoPacket::new(
            EMsg::KEMsgClientRemoveFriend,
            &pb::CMsgClientRemoveFriend {
                friendid: Some(id.0),
            },
        ))
    }
}
