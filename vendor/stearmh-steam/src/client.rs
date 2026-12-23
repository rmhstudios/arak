//! The CM client: one authenticated session with the Steam network.
//!
//! [`SteamClient`] owns a WebSocket connection, routes responses to waiting jobs,
//! turns server pushes into [`Event`]s and keeps the session alive with heartbeats.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use bytes::Bytes;
use prost::Message;
use stearmh_proto as pb;
use stearmh_proto::EMsg;
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{debug, trace, warn};

use crate::enums::{EChatEntryType, EFriendRelationship, EOSType, EPersonaState, EResult};
use crate::packet::{self, JOB_ID_NONE, Packet, ProtoPacket};
use crate::{Error, SteamId, directory, net, transport};

/// Protocol version spoken by this client.
pub const PROTOCOL_VERSION: u32 = 65580;
/// Default time to wait for a job response.
pub const JOB_TIMEOUT: Duration = Duration::from_secs(30);
/// Obfuscation mask Valve applies to the private IP sent at logon.
const IP_OBFUSCATION_MASK: u32 = 0xBAAD_F00D;

/// Information about the logged-on session.
#[derive(Debug, Clone, Default)]
pub struct Session {
    pub steam_id: SteamId,
    pub session_id: i32,
    pub cell_id: u32,
    pub logged_on: bool,
    pub country: String,
    pub vanity_url: String,
}

/// A friend's (or our own) presence.
#[derive(Debug, Clone, Default)]
pub struct Persona {
    pub steam_id: SteamId,
    pub state: Option<EPersonaState>,
    pub name: Option<String>,
    pub avatar_hash: Option<Vec<u8>>,
    pub game_app_id: Option<u32>,
    pub game_name: Option<String>,
    pub last_logoff: Option<u32>,
    pub last_seen_online: Option<u32>,
    pub rich_presence: Vec<(String, String)>,
    pub on_steam_deck: bool,
}

impl Persona {
    /// Full-size avatar URL, falling back to Steam's default avatar.
    pub fn avatar_url(&self) -> String {
        avatar_url(self.avatar_hash.as_deref())
    }
}

/// Builds an avatar URL from a raw avatar hash.
pub fn avatar_url(hash: Option<&[u8]>) -> String {
    const DEFAULT: &str = "fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb";
    let hex = match hash {
        Some(h) if h.iter().any(|&b| b != 0) => hex::encode(h),
        _ => DEFAULT.to_owned(),
    };
    format!("https://avatars.steamstatic.com/{hex}_full.jpg")
}

/// A license (package) owned by the account.
#[derive(Debug, Clone)]
pub struct License {
    pub package_id: u32,
    pub time_created: u32,
    pub access_token: u64,
}

/// Something the server told us without being asked.
#[derive(Debug, Clone)]
pub enum Event {
    /// The connection closed. `reason` is human readable.
    Disconnected { reason: String },
    /// The server ended our session.
    LoggedOff { result: EResult },
    /// Account details (sent right after logon).
    AccountInfo {
        persona_name: String,
        country: String,
    },
    /// Friends list snapshot (`incremental == false`) or delta.
    FriendsList {
        incremental: bool,
        friends: Vec<(SteamId, EFriendRelationship)>,
    },
    /// Presence updates.
    Personas(Vec<Persona>),
    /// Owned licenses.
    Licenses(Vec<License>),
    /// A one-to-one chat message or typing notification.
    FriendMessage {
        from: SteamId,
        kind: EChatEntryType,
        message: String,
        timestamp: u32,
        local_echo: bool,
    },
    /// Any other unified-service notification, still encoded.
    Notification { method: String, body: Bytes },
}

/// Credentials for [`SteamClient::logon`].
#[derive(Debug, Clone)]
pub enum LogonCredentials {
    /// Anonymous user logon: can browse public data and download free server tools.
    Anonymous,
    /// Logon with a refresh token from [`crate::auth`].
    RefreshToken {
        account_name: String,
        refresh_token: String,
    },
}

type JobSender = mpsc::UnboundedSender<ProtoPacket>;

struct Inner {
    outgoing: mpsc::UnboundedSender<Bytes>,
    jobs: Mutex<HashMap<u64, JobSender>>,
    next_job: AtomicU64,
    session: RwLock<Session>,
    events: broadcast::Sender<Event>,
    /// The newest list Steam sent; it comes by itself after logon.
    licenses: watch::Sender<Option<Vec<License>>>,
    logon_waiter: Mutex<Option<tokio::sync::oneshot::Sender<ProtoPacket>>>,
    connected: AtomicBool,
    endpoint: String,
}

/// A handle to a CM connection. Cheap to clone.
#[derive(Clone)]
pub struct SteamClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for SteamClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamClient")
            .field("endpoint", &self.inner.endpoint)
            .finish_non_exhaustive()
    }
}

impl SteamClient {
    /// Discovers CM servers and connects to the best one that answers.
    ///
    /// The least-loaded servers are tried concurrently and the first successful
    /// handshake wins, so one unreachable server or blocked port never stalls login.
    pub async fn connect() -> Result<Self, Error> {
        let http = net::http_client()?;
        let mut servers = directory::websocket_servers(&http, 0).await?;
        // Many proxies and firewalls only pass 443; prefer it when a proxy is configured.
        if net::proxy_for("cm.steampowered.com").is_some() {
            servers.sort_by_key(|s| !s.endpoint.ends_with(":443"));
        }
        let mut last = Error::Protocol("no CM servers available".into());
        for batch in servers.chunks(4).take(3) {
            let attempts = batch.iter().map(|server| {
                debug!(endpoint = %server.endpoint, dc = %server.datacenter, "connecting to CM");
                Box::pin(async move {
                    tokio::time::timeout(
                        Duration::from_secs(10),
                        Self::connect_to(&server.endpoint),
                    )
                    .await
                    .map_err(|_| Error::Timeout)
                    .and_then(|r| r)
                    .inspect_err(
                        |e| warn!(endpoint = %server.endpoint, error = %e, "CM connect failed"),
                    )
                })
            });
            match futures_util::future::select_ok(attempts).await {
                Ok((client, _rest)) => return Ok(client),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Connects to a specific `host:port` CM endpoint.
    pub async fn connect_to(endpoint: &str) -> Result<Self, Error> {
        let conn = transport::connect(endpoint).await?;
        let (events, _) = broadcast::channel(1024);
        let inner = Arc::new(Inner {
            outgoing: conn.outgoing,
            jobs: Mutex::new(HashMap::new()),
            next_job: AtomicU64::new(1),
            session: RwLock::new(Session::default()),
            events,
            licenses: watch::Sender::new(None),
            logon_waiter: Mutex::new(None),
            connected: AtomicBool::new(true),
            endpoint: endpoint.to_owned(),
        });
        tokio::spawn(dispatch_loop(Arc::downgrade(&inner), conn.incoming));

        let client = Self { inner };
        client.send(ProtoPacket::new(
            EMsg::KEMsgClientHello,
            &pb::CMsgClientHello {
                protocol_version: Some(PROTOCOL_VERSION),
            },
        ))?;
        Ok(client)
    }

    /// Subscribes to server-pushed events.
    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// The packages the account owns. Waits for Steam to send them after logon.
    pub async fn licenses(&self) -> Result<Vec<License>, Error> {
        let mut list = self.inner.licenses.subscribe();
        let list = tokio::time::timeout(Duration::from_secs(10), list.wait_for(Option::is_some))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Disconnected)?;
        Ok(list.clone().unwrap_or_default())
    }

    /// Current session snapshot.
    pub fn session(&self) -> Session {
        self.inner.session.read().expect("session lock").clone()
    }

    /// The SteamID of the logged-on user (zero before logon).
    pub fn steam_id(&self) -> SteamId {
        self.inner.session.read().expect("session lock").steam_id
    }

    pub fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::Acquire)
    }

    pub fn endpoint(&self) -> &str {
        &self.inner.endpoint
    }

    /// Sends a packet, stamping the session header.
    pub fn send(&self, mut pkt: ProtoPacket) -> Result<(), Error> {
        if !self.is_connected() {
            return Err(Error::Disconnected);
        }
        {
            let s = self.inner.session.read().expect("session lock");
            if s.logged_on || pkt.header.steamid.is_none() {
                pkt.header.steamid.get_or_insert(s.steam_id.0);
            }
            if s.session_id != 0 {
                pkt.header.client_sessionid = Some(s.session_id);
            }
        }
        trace!(emsg = pkt.emsg, "send");
        self.inner
            .outgoing
            .send(pkt.encode())
            .map_err(|_| Error::Disconnected)
    }

    fn register_job(&self) -> (u64, mpsc::UnboundedReceiver<ProtoPacket>) {
        let id = self.inner.next_job.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        self.inner.jobs.lock().expect("jobs lock").insert(id, tx);
        (id, rx)
    }

    fn finish_job(&self, id: u64) {
        self.inner.jobs.lock().expect("jobs lock").remove(&id);
    }

    /// Sends `pkt` as a job and returns every response packet until `done` says the job is complete.
    pub async fn send_job_multi(
        &self,
        mut pkt: ProtoPacket,
        mut done: impl FnMut(&ProtoPacket) -> bool,
    ) -> Result<Vec<ProtoPacket>, Error> {
        let (id, mut rx) = self.register_job();
        pkt.header.jobid_source = Some(id);
        let result = async {
            self.send(pkt)?;
            let mut out = Vec::new();
            loop {
                let resp = tokio::time::timeout(JOB_TIMEOUT, rx.recv())
                    .await
                    .map_err(|_| Error::Timeout)?
                    .ok_or(Error::Disconnected)?;
                let finished = done(&resp);
                out.push(resp);
                if finished {
                    return Ok(out);
                }
            }
        }
        .await;
        self.finish_job(id);
        result
    }

    /// Sends `pkt` as a job and waits for the single response.
    pub async fn send_job(&self, pkt: ProtoPacket) -> Result<ProtoPacket, Error> {
        let mut v = self.send_job_multi(pkt, |_| true).await?;
        v.pop().ok_or(Error::Disconnected)
    }

    /// Calls a unified service method such as `"Player.GetOwnedGames#1"`.
    pub async fn call<Req, Resp>(&self, method: &str, request: &Req) -> Result<Resp, Error>
    where
        Req: Message,
        Resp: Message + Default,
    {
        let authed = self.inner.session.read().expect("session lock").logged_on;
        let emsg = if authed {
            EMsg::KEMsgServiceMethodCallFromClient
        } else {
            EMsg::KEMsgServiceMethodCallFromClientNonAuthed
        };
        let mut pkt = ProtoPacket::new(emsg, request);
        pkt.header.target_job_name = Some(method.to_owned());
        let resp = self.send_job(pkt).await?;
        let result = resp.eresult();
        if !result.is_ok() {
            return Err(Error::Service {
                method: method.to_owned(),
                result,
                message: resp.header.error_message.clone().unwrap_or_default(),
            });
        }
        resp.decode()
    }

    /// Sends a unified service notification (no response expected).
    pub fn notify<Req: Message>(&self, method: &str, request: &Req) -> Result<(), Error> {
        let mut pkt = ProtoPacket::new(EMsg::KEMsgServiceMethodCallFromClient, request);
        pkt.header.target_job_name = Some(method.to_owned());
        self.send(pkt)
    }

    /// Logs on. On success the session is live and heartbeats are running.
    pub async fn logon(&self, credentials: &LogonCredentials) -> Result<Session, Error> {
        let mut body = pb::CMsgClientLogon {
            protocol_version: Some(PROTOCOL_VERSION),
            client_os_type: Some(EOSType::current().value() as u32),
            client_language: Some("english".into()),
            cell_id: Some(0),
            client_package_version: Some(1771),
            supports_rate_limit_response: Some(true),
            machine_name: Some(machine_name()),
            obfuscated_private_ip: Some(pb::CMsgIpAddress {
                ip: Some(pb::c_msg_ip_address::Ip::V4(IP_OBFUSCATION_MASK)),
            }),
            ..Default::default()
        };
        let steam_id = match credentials {
            LogonCredentials::Anonymous => SteamId::anonymous(),
            LogonCredentials::RefreshToken {
                account_name,
                refresh_token,
            } => {
                body.account_name = Some(account_name.clone());
                body.access_token = Some(refresh_token.clone());
                body.should_remember_password = Some(true);
                SteamId::individual(0)
            }
        };
        let mut pkt = ProtoPacket::new(EMsg::KEMsgClientLogon, &body);
        pkt.header.steamid = Some(steam_id.0);

        let (tx, rx) = tokio::sync::oneshot::channel();
        *self.inner.logon_waiter.lock().expect("logon lock") = Some(tx);
        self.send(pkt)?;
        let resp = tokio::time::timeout(JOB_TIMEOUT, rx)
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Disconnected)?;
        let body: pb::CMsgClientLogonResponse = resp.decode()?;
        let result = EResult::from(body.eresult.unwrap_or(2));
        if !result.is_ok() {
            return Err(Error::Logon(result));
        }

        let session = {
            let mut s = self.inner.session.write().expect("session lock");
            s.steam_id = SteamId(resp.header.steamid.unwrap_or_default());
            s.session_id = resp.header.client_sessionid.unwrap_or_default();
            s.cell_id = body.cell_id.unwrap_or_default();
            s.country = body.ip_country_code.clone().unwrap_or_default();
            s.vanity_url = body.vanity_url.clone().unwrap_or_default();
            s.logged_on = true;
            s.clone()
        };

        let interval = body.heartbeat_seconds.filter(|&s| s > 0).unwrap_or(9) as u64;
        tokio::spawn(heartbeat_loop(
            Arc::downgrade(&self.inner),
            Duration::from_secs(interval),
        ));
        Ok(session)
    }

    /// Logs off cleanly.
    pub fn logoff(&self) -> Result<(), Error> {
        self.send(ProtoPacket::new(
            EMsg::KEMsgClientLogOff,
            &pb::CMsgClientLogOff::default(),
        ))?;
        self.inner.session.write().expect("session lock").logged_on = false;
        Ok(())
    }
}

fn machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Arak".to_owned())
}

async fn heartbeat_loop(inner: Weak<Inner>, every: Duration) {
    let mut tick = tokio::time::interval(every);
    tick.tick().await;
    loop {
        tick.tick().await;
        let Some(inner) = inner.upgrade() else { return };
        if !inner.connected.load(Ordering::Acquire) {
            return;
        }
        let client = SteamClient { inner };
        if client
            .send(ProtoPacket::new(
                EMsg::KEMsgClientHeartBeat,
                &pb::CMsgClientHeartBeat {
                    send_reply: Some(false),
                },
            ))
            .is_err()
        {
            return;
        }
    }
}

async fn dispatch_loop(
    inner: Weak<Inner>,
    mut incoming: mpsc::UnboundedReceiver<Result<Bytes, Error>>,
) {
    let reason = loop {
        let Some(item) = incoming.recv().await else {
            break "connection closed".to_owned();
        };
        let frame = match item {
            Ok(f) => f,
            Err(e) => break e.to_string(),
        };
        let Some(inner) = inner.upgrade() else { return };
        if let Err(e) = handle_frame(&inner, frame, 0) {
            warn!(error = %e, "dropping malformed frame");
        }
    };
    if let Some(inner) = inner.upgrade() {
        inner.connected.store(false, Ordering::Release);
        inner.session.write().expect("session lock").logged_on = false;
        inner.jobs.lock().expect("jobs lock").clear();
        inner.logon_waiter.lock().expect("logon lock").take();
        let _ = inner.events.send(Event::Disconnected { reason });
    }
}

fn handle_frame(inner: &Arc<Inner>, frame: Bytes, depth: u8) -> Result<(), Error> {
    let pkt = match packet::decode(frame)? {
        Packet::Proto(p) => *p,
        Packet::Legacy { emsg, .. } => {
            trace!(emsg, "ignoring legacy frame");
            return Ok(());
        }
    };
    trace!(emsg = pkt.emsg, "recv");

    if pkt.kind() == Some(EMsg::KEMsgMulti) {
        if depth > 2 {
            return Err(Error::Protocol("nested multi too deep".into()));
        }
        let multi: pb::CMsgMulti = pkt.decode()?;
        for inner_frame in packet::unpack_multi(&multi)? {
            handle_frame(inner, inner_frame, depth + 1)?;
        }
        return Ok(());
    }

    if let Some(target) = pkt.header.jobid_target.filter(|&j| j != JOB_ID_NONE) {
        let sender = inner.jobs.lock().expect("jobs lock").get(&target).cloned();
        if let Some(tx) = sender {
            let _ = tx.send(pkt);
            return Ok(());
        }
    }

    let emit = |e: Event| {
        let _ = inner.events.send(e);
    };

    match pkt.kind() {
        Some(EMsg::KEMsgClientLogOnResponse) => {
            if let Some(tx) = inner.logon_waiter.lock().expect("logon lock").take() {
                let _ = tx.send(pkt);
            }
        }
        Some(EMsg::KEMsgClientLoggedOff) => {
            let body: pb::CMsgClientLoggedOff = pkt.decode()?;
            inner.session.write().expect("session lock").logged_on = false;
            emit(Event::LoggedOff {
                result: EResult::from(body.eresult.unwrap_or(2)),
            });
        }
        Some(EMsg::KEMsgClientAccountInfo) => {
            let body: pb::CMsgClientAccountInfo = pkt.decode()?;
            emit(Event::AccountInfo {
                persona_name: body.persona_name.unwrap_or_default(),
                country: body.ip_country.unwrap_or_default(),
            });
        }
        Some(EMsg::KEMsgClientFriendsList) => {
            let body: pb::CMsgClientFriendsList = pkt.decode()?;
            emit(Event::FriendsList {
                incremental: body.bincremental.unwrap_or(false),
                friends: body
                    .friends
                    .iter()
                    .map(|f| {
                        (
                            SteamId(f.ulfriendid.unwrap_or_default()),
                            EFriendRelationship::from(f.efriendrelationship.unwrap_or(0)),
                        )
                    })
                    .collect(),
            });
        }
        Some(EMsg::KEMsgClientPersonaState) => {
            let body: pb::CMsgClientPersonaState = pkt.decode()?;
            emit(Event::Personas(
                body.friends.into_iter().map(persona_from_proto).collect(),
            ));
        }
        Some(EMsg::KEMsgClientLicenseList) => {
            let body: pb::CMsgClientLicenseList = pkt.decode()?;
            let licenses: Vec<License> = body
                .licenses
                .iter()
                .map(|l| License {
                    package_id: l.package_id.unwrap_or_default(),
                    time_created: l.time_created.unwrap_or_default(),
                    access_token: l.access_token.unwrap_or_default(),
                })
                .collect();
            inner.licenses.send_replace(Some(licenses.clone()));
            emit(Event::Licenses(licenses));
        }
        Some(EMsg::KEMsgServiceMethod) => {
            let method = pkt.header.target_job_name.clone().unwrap_or_default();
            if method == "FriendMessagesClient.IncomingMessage#1" {
                let n: pb::CFriendMessagesIncomingMessageNotification = pkt.decode()?;
                emit(Event::FriendMessage {
                    from: SteamId(n.steamid_friend.unwrap_or_default()),
                    kind: EChatEntryType::from(n.chat_entry_type.unwrap_or(1)),
                    message: n.message.unwrap_or_default(),
                    timestamp: n.rtime32_server_timestamp.unwrap_or_default(),
                    local_echo: n.local_echo.unwrap_or(false),
                });
            } else {
                emit(Event::Notification {
                    method,
                    body: pkt.body,
                });
            }
        }
        other => trace!(?other, emsg = pkt.emsg, "unhandled message"),
    }
    Ok(())
}

fn persona_from_proto(f: pb::c_msg_client_persona_state::Friend) -> Persona {
    Persona {
        steam_id: SteamId(f.friendid.unwrap_or_default()),
        state: f.persona_state.map(EPersonaState::from),
        name: f.player_name,
        avatar_hash: f.avatar_hash,
        game_app_id: f.game_played_app_id.filter(|&a| a != 0),
        game_name: f.game_name.filter(|n| !n.is_empty()),
        last_logoff: f.last_logoff,
        last_seen_online: f.last_seen_online,
        rich_presence: f
            .rich_presence
            .into_iter()
            .map(|kv| (kv.key.unwrap_or_default(), kv.value.unwrap_or_default()))
            .collect(),
        on_steam_deck: f.on_steam_deck.unwrap_or(false),
    }
}
