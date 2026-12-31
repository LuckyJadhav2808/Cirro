//! Telegram backend (MTProto via grammers). Uses raw API calls for transfers so
//! that chunk parallelism, memory use and flood waits are under our control.
use super::{CHUNK, Channel, ChannelInfo, Msg, Remote};
use crate::{Error, Result};
use async_trait::async_trait;
use grammers_client::client::PasswordToken;
use grammers_client::{Client, InvocationError, SignInError};
use grammers_mtsender::{ConnectionParams, SenderPool};
use grammers_session::storages::MemorySession;
use grammers_session::{Session, SessionData};
use grammers_tl_types as tl;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::JoinSet;

const ABOUT: &str = "stowage:v1 — storage channel. Do not post, edit or add members.";
const PARALLEL_CHUNKS: usize = 4;
const BIG_FILE: u64 = 10 * 1024 * 1024;
const MAX_CHUNK_RETRIES: u32 = 3;
const MAX_CHUNK_RETRY_SECS: u64 = 60;

fn mime_for(name: &str) -> &'static str {
    let ext = name
        .rsplit('.')
        .next()
        .filter(|e| *e != name)
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("txt" | "md" | "log" | "csv") => "text/plain",
        Some("json") => "application/json",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        Some("flac") => "audio/flac",
        Some("wav") => "audio/wav",
        Some("ogg" | "opus") => "audio/ogg",
        Some("zip") => "application/zip",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("epub") => "application/epub+zip",
        _ => "application/octet-stream",
    }
}

fn chunk_retry_delay(err: &Error, attempt: u32) -> Option<Duration> {
    if attempt >= MAX_CHUNK_RETRIES {
        return None;
    }
    match err {
        Error::Flood(secs) if *secs <= MAX_CHUNK_RETRY_SECS => {
            Some(Duration::from_secs((*secs).max(1)))
        }
        Error::Network(_) => Some(Duration::from_millis(500 * (1u64 << attempt))),
        _ => None,
    }
}

async fn upload_chunk_with_retry(
    client: Client,
    big: bool,
    file_id: i64,
    file_part: i32,
    total: i32,
    bytes: Vec<u8>,
) -> Result<()> {
    let mut attempt = 0;
    loop {
        let result = if big {
            client
                .invoke(&tl::functions::upload::SaveBigFilePart {
                    file_id,
                    file_part,
                    file_total_parts: total,
                    bytes: bytes.clone(),
                })
                .await
        } else {
            client
                .invoke(&tl::functions::upload::SaveFilePart {
                    file_id,
                    file_part,
                    bytes: bytes.clone(),
                })
                .await
        };
        let err = match result {
            Ok(true) => return Ok(()),
            Ok(false) => Error::Network("telegram rejected uploaded chunk".into()),
            Err(e) => map_err(e),
        };
        let Some(delay) = chunk_retry_delay(&err, attempt) else {
            return Err(err);
        };
        tokio::time::sleep(delay).await;
        attempt += 1;
    }
}

/// The app's own credentials, supplied at build time (or by env for development).
/// Users are never asked for these.
pub fn api_credentials() -> Result<(i32, String)> {
    let id = std::env::var("TG_API_ID")
        .ok()
        .or_else(|| option_env!("TG_API_ID").map(Into::into))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let hash = std::env::var("TG_API_HASH")
        .ok()
        .or_else(|| option_env!("TG_API_HASH").map(Into::into))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    match (id.and_then(|v| v.parse().ok()), hash) {
        (Some(id), Some(hash)) => Ok((id, hash)),
        _ => Err(Error::Invalid(
            "This build has no Telegram API credentials. Build it with TG_API_ID and TG_API_HASH."
                .into(),
        )),
    }
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
pub struct SavedSession {
    home_dc: i32,
    keys: HashMap<i32, String>,
}

pub enum LoginStep {
    Done(String),
    CodeSent,
    PasswordNeeded(Option<String>),
    /// Show this `tg://login` link as a QR code and poll again.
    Qr(String),
}

#[derive(Default)]
struct Pending {
    code: Option<grammers_client::client::LoginToken>,
    password: Option<PasswordToken>,
}

pub struct TelegramRemote {
    client: Client,
    session: Arc<MemorySession>,
    api_id: i32,
    api_hash: String,
    pending: tokio::sync::Mutex<Pending>,
    channels: Mutex<HashMap<i64, i64>>,
    locations: Mutex<HashMap<(i64, i32), (i32, tl::enums::InputFileLocation)>>,
    imported: Mutex<Vec<i32>>,
}

fn map_err(e: InvocationError) -> Error {
    match e {
        InvocationError::Rpc(r) if r.code == 420 => Error::Flood(r.value.unwrap_or(30) as u64),
        InvocationError::Rpc(r) if r.code == 401 && r.name != "SESSION_PASSWORD_NEEDED" => {
            Error::SignedOut
        }
        InvocationError::Rpc(r) if r.name == "CHANNEL_PRIVATE" || r.name == "CHANNEL_INVALID" => {
            Error::NotFound("drive channel (deleted or no longer accessible)".into())
        }
        InvocationError::Rpc(r) if r.code >= 500 => Error::Network(r.name),
        InvocationError::Rpc(r) => Error::Remote(r.name),
        other => Error::Network(other.to_string()),
    }
}

fn sign_in_err(e: SignInError) -> Error {
    match e {
        SignInError::InvalidCode => Error::Remote("PHONE_CODE_INVALID".into()),
        SignInError::SignUpRequired => Error::Invalid(
            "No account for this number. Create it in the official app first.".into(),
        ),
        SignInError::InvalidPassword(_) => Error::Remote("PASSWORD_HASH_INVALID".into()),
        SignInError::Other(e) => map_err(e),
        _ => Error::Other("sign-in failed".into()),
    }
}

impl TelegramRemote {
    pub fn connect(saved: Option<SavedSession>, proxy: Option<String>) -> Result<Self> {
        let (api_id, api_hash) = api_credentials()?;
        let mut data = SessionData::default();
        if let Some(saved) = saved {
            data.home_dc = saved.home_dc;
            for (dc, key) in saved.keys {
                if let (Some(opt), Ok(key)) =
                    (data.dc_options.get_mut(&dc), crate::crypto::unhex(&key))
                {
                    opt.auth_key = key.try_into().ok();
                }
            }
        }
        let session = Arc::new(MemorySession::from(data));
        let params = ConnectionParams {
            app_version: env!("CARGO_PKG_VERSION").into(),
            proxy_url: proxy.filter(|p| !p.is_empty()),
            ..Default::default()
        };
        let SenderPool { runner, handle, .. } =
            SenderPool::with_configuration(Arc::clone(&session), api_id, params);
        tokio::spawn(runner.run());
        Ok(Self {
            client: Client::new(handle),
            session,
            api_id,
            api_hash,
            pending: Default::default(),
            channels: Default::default(),
            locations: Default::default(),
            imported: Default::default(),
        })
    }

    /// Authorization keys to persist (the caller encrypts them).
    pub fn save(&self) -> Result<SavedSession> {
        let fail = |_| Error::Other("session unavailable".into());
        let mut saved = SavedSession {
            home_dc: self.session.home_dc_id().map_err(fail)?,
            keys: HashMap::new(),
        };
        for dc in 1..=5 {
            if let Some(key) = self
                .session
                .dc_option(dc)
                .map_err(fail)?
                .and_then(|o| o.auth_key)
            {
                saved.keys.insert(dc, crate::crypto::hex(&key));
            }
        }
        Ok(saved)
    }

    pub async fn send_code(&self, phone: &str) -> Result<LoginStep> {
        let token = self
            .client
            .request_login_code(phone, &self.api_hash)
            .await
            .map_err(map_err)?;
        self.pending.lock().await.code = Some(token);
        Ok(LoginStep::CodeSent)
    }

    pub async fn sign_in(&self, code: &str) -> Result<LoginStep> {
        let mut pending = self.pending.lock().await;
        let token = pending
            .code
            .as_ref()
            .ok_or_else(|| Error::Invalid("Request a new code first".into()))?;
        match self.client.sign_in(token, code).await {
            Ok(user) => Ok(LoginStep::Done(user.full_name())),
            Err(SignInError::PasswordRequired(t)) => {
                let hint = t.hint().map(str::to_string);
                pending.password = Some(t);
                Ok(LoginStep::PasswordNeeded(hint))
            }
            Err(e) => Err(sign_in_err(e)),
        }
    }

    pub async fn password(&self, password: &str) -> Result<LoginStep> {
        let mut pending = self.pending.lock().await;
        let token = match pending.password.take() {
            Some(t) => t,
            None => self.password_token().await?,
        };
        match self.client.check_password(token, password.trim()).await {
            Ok(user) => Ok(LoginStep::Done(user.full_name())),
            Err(SignInError::InvalidPassword(t)) => {
                pending.password = Some(t);
                Err(Error::Remote("PASSWORD_HASH_INVALID".into()))
            }
            Err(e) => Err(sign_in_err(e)),
        }
    }

    async fn password_token(&self) -> Result<PasswordToken> {
        let p: tl::types::account::Password = self
            .client
            .invoke(&tl::functions::account::GetPassword {})
            .await
            .map_err(map_err)?
            .into();
        Ok(PasswordToken::new(p))
    }

    /// Call repeatedly (every few seconds) until it returns `Done`.
    pub async fn qr_poll(&self) -> Result<LoginStep> {
        use tl::enums::auth::LoginToken as T;
        let request = tl::functions::auth::ExportLoginToken {
            api_id: self.api_id,
            api_hash: self.api_hash.clone(),
            except_ids: Vec::new(),
        };
        let mut result = self.client.invoke(&request).await;
        if let Ok(T::MigrateTo(m)) = &result {
            let dc = m.dc_id;
            let import = tl::functions::auth::ImportLoginToken {
                token: m.token.clone(),
            };
            self.session
                .set_home_dc_id(dc)
                .await
                .map_err(|_| Error::Other("session unavailable".into()))?;
            result = self.client.invoke_in_dc(dc, &import).await;
        }
        match result {
            Ok(T::Token(t)) => Ok(LoginStep::Qr(format!(
                "tg://login?token={}",
                data_encoding::BASE64URL_NOPAD.encode(&t.token)
            ))),
            Ok(T::Success(s)) => match s.authorization {
                tl::enums::auth::Authorization::Authorization(a) => {
                    let name = match a.user {
                        tl::enums::User::User(u) => u.first_name.unwrap_or_default(),
                        _ => String::new(),
                    };
                    Ok(LoginStep::Done(name))
                }
                _ => Err(Error::Invalid("This number has no account yet".into())),
            },
            Ok(T::MigrateTo(_)) => Err(Error::Other("unexpected datacenter move".into())),
            Err(e) if e.is("SESSION_PASSWORD_NEEDED") => {
                let token = self.password_token().await?;
                let hint = token.hint().map(str::to_string);
                self.pending.lock().await.password = Some(token);
                Ok(LoginStep::PasswordNeeded(hint))
            }
            Err(e) => Err(map_err(e)),
        }
    }

    pub async fn sign_out(&self) -> Result<()> {
        self.client.sign_out().await.map(drop).map_err(map_err)
    }

    async fn input_channel(&self, id: i64) -> Result<tl::enums::InputChannel> {
        let known = self.channels.lock().expect("lock").get(&id).copied();
        let access_hash = match known {
            Some(h) => h,
            None => {
                self.own_channels().await?;
                *self
                    .channels
                    .lock()
                    .expect("lock")
                    .get(&id)
                    .ok_or_else(|| Error::NotFound("drive channel".into()))?
            }
        };
        Ok(tl::types::InputChannel {
            channel_id: id,
            access_hash,
        }
        .into())
    }

    async fn input_peer(&self, id: i64) -> Result<tl::enums::InputPeer> {
        let tl::enums::InputChannel::Channel(c) = self.input_channel(id).await? else {
            return Err(Error::NotFound("drive channel".into()));
        };
        Ok(tl::types::InputPeerChannel {
            channel_id: c.channel_id,
            access_hash: c.access_hash,
        }
        .into())
    }

    /// Broadcast channels created by this user, from the dialog list.
    async fn own_channels(&self) -> Result<Vec<i64>> {
        let mut out = Vec::new();
        let (mut offset_date, mut offset_id) = (0, 0);
        let mut offset_peer: tl::enums::InputPeer = tl::enums::InputPeer::Empty;
        loop {
            let request = tl::functions::messages::GetDialogs {
                exclude_pinned: false,
                folder_id: None,
                offset_date,
                offset_id,
                offset_peer: offset_peer.clone(),
                limit: 100,
                hash: 0,
            };
            use tl::enums::messages::Dialogs as D;
            let (dialogs, messages, chats, users, done) =
                match self.client.invoke(&request).await.map_err(map_err)? {
                    D::Dialogs(d) => (d.dialogs, d.messages, d.chats, d.users, true),
                    D::Slice(d) => {
                        let done = d.dialogs.len() < 100;
                        (d.dialogs, d.messages, d.chats, d.users, done)
                    }
                    D::NotModified(_) => break,
                };
            for chat in &chats {
                if let tl::enums::Chat::Channel(c) = chat
                    && let Some(hash) = c.access_hash
                    && c.creator
                    && c.broadcast
                {
                    self.channels.lock().expect("lock").insert(c.id, hash);
                    out.push(c.id);
                }
            }
            let Some(tl::enums::Dialog::Dialog(last)) = dialogs.last() else {
                break;
            };
            let date = messages.iter().rev().find_map(|m| match m {
                tl::enums::Message::Message(m)
                    if m.id == last.top_message && m.peer_id == last.peer =>
                {
                    Some(m.date)
                }
                tl::enums::Message::Service(m)
                    if m.id == last.top_message && m.peer_id == last.peer =>
                {
                    Some(m.date)
                }
                _ => None,
            });
            let next_peer = match &last.peer {
                tl::enums::Peer::Channel(p) => chats.iter().find_map(|c| match c {
                    tl::enums::Chat::Channel(c) if c.id == p.channel_id => Some(
                        tl::types::InputPeerChannel {
                            channel_id: c.id,
                            access_hash: c.access_hash.unwrap_or(0),
                        }
                        .into(),
                    ),
                    _ => None,
                }),
                tl::enums::Peer::Chat(p) => {
                    Some(tl::types::InputPeerChat { chat_id: p.chat_id }.into())
                }
                tl::enums::Peer::User(p) => users.iter().find_map(|u| match u {
                    tl::enums::User::User(u) if u.id == p.user_id => Some(
                        tl::types::InputPeerUser {
                            user_id: u.id,
                            access_hash: u.access_hash.unwrap_or(0),
                        }
                        .into(),
                    ),
                    _ => None,
                }),
            };
            let next_date = date.unwrap_or(offset_date);
            if done || (next_date == offset_date && last.top_message == offset_id) {
                break;
            }
            offset_date = next_date;
            offset_id = last.top_message;
            offset_peer = next_peer.unwrap_or(tl::enums::InputPeer::Empty);
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    async fn full_channel(
        &self,
        id: i64,
    ) -> Result<(tl::types::ChannelFull, Vec<tl::enums::Chat>)> {
        let channel = self.input_channel(id).await?;
        let tl::enums::messages::ChatFull::Full(full) = self
            .client
            .invoke(&tl::functions::channels::GetFullChannel { channel })
            .await
            .map_err(map_err)?;
        match full.full_chat {
            tl::enums::ChatFull::ChannelFull(f) => Ok((f, full.chats)),
            _ => Err(Error::NotFound("drive channel".into())),
        }
    }

    async fn page(
        &self,
        id: i64,
        offset_id: i32,
        min_id: i32,
        add_offset: i32,
    ) -> Result<Vec<tl::enums::Message>> {
        let request = tl::functions::messages::GetHistory {
            peer: self.input_peer(id).await?,
            offset_id,
            offset_date: 0,
            add_offset,
            limit: 100,
            max_id: 0,
            min_id,
            hash: 0,
        };
        use tl::enums::messages::Messages as M;
        Ok(match self.client.invoke(&request).await.map_err(map_err)? {
            M::Messages(m) => m.messages,
            M::Slice(m) => m.messages,
            M::ChannelMessages(m) => m.messages,
            M::NotModified(_) => Vec::new(),
        })
    }

    async fn location(
        &self,
        channel: i64,
        msg: i32,
    ) -> Result<(i32, tl::enums::InputFileLocation)> {
        if let Some(found) = self.locations.lock().expect("lock").get(&(channel, msg)) {
            return Ok(found.clone());
        }
        let request = tl::functions::channels::GetMessages {
            channel: self.input_channel(channel).await?,
            id: vec![tl::types::InputMessageId { id: msg }.into()],
        };
        use tl::enums::messages::Messages as M;
        let messages = match self.client.invoke(&request).await.map_err(map_err)? {
            M::ChannelMessages(m) => m.messages,
            M::Messages(m) => m.messages,
            M::Slice(m) => m.messages,
            M::NotModified(_) => Vec::new(),
        };
        let found = messages.iter().find_map(|m| match m {
            tl::enums::Message::Message(m) => document(m),
            _ => None,
        });
        let d = found.ok_or_else(|| Error::NotFound(format!("file data of message {msg}")))?;
        let value = (
            d.dc_id,
            tl::types::InputDocumentFileLocation {
                id: d.id,
                access_hash: d.access_hash,
                file_reference: d.file_reference.clone(),
                thumb_size: String::new(),
            }
            .into(),
        );
        let mut cache = self.locations.lock().expect("lock");
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert((channel, msg), value.clone());
        Ok(value)
    }
}

fn document(m: &tl::types::Message) -> Option<&tl::types::Document> {
    match m.media.as_ref()? {
        tl::enums::MessageMedia::Document(d) => match d.document.as_ref()? {
            tl::enums::Document::Document(d) => Some(d),
            _ => None,
        },
        _ => None,
    }
}

/// The id of the message created by a send or forward call.
fn sent_id(updates: tl::enums::Updates) -> Result<i32> {
    let list = match updates {
        tl::enums::Updates::Updates(u) => u.updates,
        tl::enums::Updates::Combined(u) => u.updates,
        tl::enums::Updates::UpdateShortSentMessage(u) => return Ok(u.id),
        _ => Vec::new(),
    };
    list.iter()
        .find_map(|u| match u {
            tl::enums::Update::MessageId(m) => Some(m.id),
            _ => None,
        })
        .ok_or_else(|| Error::Network("Telegram did not confirm the message".into()))
}

fn random_i64() -> i64 {
    i64::from_be_bytes(crate::crypto::random())
}

#[async_trait]
impl Remote for TelegramRemote {
    async fn list_drives(&self) -> Result<Vec<Channel>> {
        let mut out = Vec::new();
        for id in self.own_channels().await? {
            let (full, _) = self.full_channel(id).await?;
            if !full.about.starts_with("stowage:") {
                continue;
            }
            // The descriptor is among the first messages of the channel.
            let first = self.page(id, 1, 0, -20).await?;
            let descriptor = first.iter().rev().find_map(|m| match m {
                tl::enums::Message::Message(m) if m.message.starts_with("stwd:") => {
                    Some(m.message.clone())
                }
                _ => None,
            });
            if let Some(descriptor) = descriptor {
                out.push(Channel { id, descriptor });
            }
        }
        Ok(out)
    }

    async fn create_drive(&self, title: &str, descriptor: &str) -> Result<i64> {
        let request = tl::functions::channels::CreateChannel {
            broadcast: true,
            megagroup: false,
            for_import: false,
            forum: false,
            title: title.into(),
            about: ABOUT.into(),
            geo_point: None,
            address: None,
            ttl_period: None,
        };
        let chats = match self.client.invoke(&request).await.map_err(map_err)? {
            tl::enums::Updates::Updates(u) => u.chats,
            tl::enums::Updates::Combined(u) => u.chats,
            _ => Vec::new(),
        };
        let (id, hash) = chats
            .iter()
            .find_map(|c| match c {
                tl::enums::Chat::Channel(c) => Some((c.id, c.access_hash?)),
                _ => None,
            })
            .ok_or_else(|| Error::Network("channel creation was not confirmed".into()))?;
        self.channels.lock().expect("lock").insert(id, hash);
        self.send_text(id, descriptor).await?;
        Ok(id)
    }

    async fn channel_info(&self, channel: i64) -> Result<ChannelInfo> {
        let (full, chats) = self.full_channel(channel).await?;
        let public = chats.iter().any(|c| {
            matches!(c, tl::enums::Chat::Channel(c) if c.id == channel
                && (c.username.is_some() || c.usernames.as_ref().is_some_and(|u| !u.is_empty())))
        });
        Ok(ChannelInfo {
            public,
            members: full.participants_count.unwrap_or(1) as u32,
        })
    }

    async fn history(&self, channel: i64, after: i32) -> Result<Vec<Msg>> {
        let mut out = Vec::new();
        let mut offset = 0;
        loop {
            let page = self.page(channel, offset, after, 0).await?;
            let Some(oldest) = page.iter().map(|m| m.id()).min() else {
                break;
            };
            for m in page {
                if let tl::enums::Message::Message(m) = m {
                    let doc = document(&m).map(|d| {
                        let name = d.attributes.iter().find_map(|a| match a {
                            tl::enums::DocumentAttribute::Filename(f) => Some(f.file_name.clone()),
                            _ => None,
                        });
                        (
                            d.size as u64,
                            name.unwrap_or_else(|| format!("file-{}", m.id)),
                        )
                    });
                    out.push(Msg {
                        id: m.id,
                        date: m.date as i64,
                        text: m.message,
                        doc,
                    });
                }
            }
            if oldest <= after + 1 || oldest == offset {
                break;
            }
            offset = oldest;
        }
        out.sort_by_key(|m| m.id);
        out.dedup_by_key(|m| m.id);
        Ok(out)
    }

    async fn send_text(&self, channel: i64, text: &str) -> Result<i32> {
        let request = tl::functions::messages::SendMessage {
            no_webpage: true,
            silent: true,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: self.input_peer(channel).await?,
            reply_to: None,
            message: text.into(),
            random_id: random_i64(),
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
            rich_message: None,
        };
        sent_id(self.client.invoke(&request).await.map_err(map_err)?)
    }

    async fn upload(
        &self,
        channel: i64,
        caption: oneshot::Receiver<String>,
        name: &str,
        size: u64,
        mut chunks: mpsc::Receiver<Vec<u8>>,
    ) -> Result<i32> {
        let file_id = random_i64();
        let big = size > BIG_FILE;
        let total = size.div_ceil(CHUNK as u64) as i32;
        let slots = Arc::new(Semaphore::new(PARALLEL_CHUNKS));
        let mut tasks: JoinSet<Result<()>> = JoinSet::new();
        let mut index = 0;
        let mut md5_ctx = (!big).then(md5::Context::new);
        while let Some(bytes) = chunks.recv().await {
            let permit = slots
                .clone()
                .acquire_owned()
                .await
                .map_err(|e| Error::Other(e.to_string()))?;
            while let Some(done) = tasks.try_join_next() {
                done.map_err(|e| Error::Other(e.to_string()))??;
            }
            if let Some(ctx) = md5_ctx.as_mut() {
                ctx.consume(&bytes);
            }
            let client = self.client.clone();
            let file_part = index;
            index += 1;
            tasks.spawn(async move {
                let _permit = permit;
                upload_chunk_with_retry(client, big, file_id, file_part, total, bytes).await
            });
        }
        while let Some(done) = tasks.join_next().await {
            done.map_err(|e| Error::Other(e.to_string()))??;
        }
        if index != total {
            return Err(Error::Network("upload ended early".into()));
        }
        let caption = caption
            .await
            .map_err(|_| Error::Network("upload ended early".into()))?;
        let file: tl::enums::InputFile = if big {
            tl::types::InputFileBig {
                id: file_id,
                parts: total,
                name: name.into(),
            }
            .into()
        } else {
            let md5_checksum = format!("{:x}", md5_ctx.expect("md5 context").finalize());
            tl::types::InputFile {
                id: file_id,
                parts: total,
                name: name.into(),
                md5_checksum,
            }
            .into()
        };
        let media = tl::types::InputMediaUploadedDocument {
            nosound_video: false,
            force_file: true,
            spoiler: false,
            file,
            thumb: None,
            mime_type: mime_for(name).into(),
            attributes: vec![
                tl::types::DocumentAttributeFilename {
                    file_name: name.into(),
                }
                .into(),
            ],
            stickers: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        };
        let request = tl::functions::messages::SendMedia {
            silent: true,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: self.input_peer(channel).await?,
            reply_to: None,
            media: media.into(),
            message: caption,
            random_id: random_i64(),
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        sent_id(self.client.invoke(&request).await.map_err(map_err)?)
    }

    async fn download_chunk(&self, channel: i64, msg: i32, offset: u64) -> Result<Vec<u8>> {
        let mut refreshed = false;
        loop {
            let (dc, location) = self.location(channel, msg).await?;
            let request = tl::functions::upload::GetFile {
                precise: false,
                cdn_supported: false,
                location,
                offset: offset as i64,
                limit: CHUNK as i32,
            };
            match self.client.invoke_in_dc(dc, &request).await {
                Ok(tl::enums::upload::File::File(f)) => return Ok(f.bytes),
                Ok(tl::enums::upload::File::CdnRedirect(_)) => {
                    return Err(Error::Other("unexpected CDN redirect".into()));
                }
                // File references expire; fetch the message again once.
                Err(InvocationError::Rpc(e))
                    if e.name.starts_with("FILE_REFERENCE") && !refreshed =>
                {
                    refreshed = true;
                    self.locations.lock().expect("lock").remove(&(channel, msg));
                }
                // First use of another datacenter needs our authorization copied.
                Err(InvocationError::Rpc(e))
                    if e.name == "AUTH_KEY_UNREGISTERED"
                        && !self.imported.lock().expect("lock").contains(&dc) =>
                {
                    let tl::enums::auth::ExportedAuthorization::Authorization(a) = self
                        .client
                        .invoke(&tl::functions::auth::ExportAuthorization { dc_id: dc })
                        .await
                        .map_err(map_err)?;
                    self.client
                        .invoke_in_dc(
                            dc,
                            &tl::functions::auth::ImportAuthorization {
                                id: a.id,
                                bytes: a.bytes,
                            },
                        )
                        .await
                        .map_err(map_err)?;
                    self.imported.lock().expect("lock").push(dc);
                }
                Err(e) => return Err(map_err(e)),
            }
        }
    }

    async fn forward(&self, from: i64, to: i64, msg: i32) -> Result<i32> {
        let request = tl::functions::messages::ForwardMessages {
            silent: true,
            background: false,
            with_my_score: false,
            drop_author: true,
            drop_media_captions: false,
            from_ephemeral: false,
            noforwards: false,
            allow_paid_floodskip: false,
            from_peer: self.input_peer(from).await?,
            id: vec![msg],
            random_id: vec![random_i64()],
            to_peer: self.input_peer(to).await?,
            top_msg_id: None,
            reply_to: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            video_timestamp: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        sent_id(self.client.invoke(&request).await.map_err(map_err)?)
    }

    async fn delete(&self, channel: i64, msgs: &[i32]) -> Result<()> {
        for chunk in msgs.chunks(100) {
            let request = tl::functions::channels::DeleteMessages {
                channel: self.input_channel(channel).await?,
                id: chunk.to_vec(),
            };
            self.client.invoke(&request).await.map_err(map_err)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_network_errors_with_backoff_up_to_limit() {
        let err = Error::Network("reset".into());
        assert_eq!(chunk_retry_delay(&err, 0), Some(Duration::from_millis(500)));
        assert_eq!(
            chunk_retry_delay(&err, 1),
            Some(Duration::from_millis(1000))
        );
        assert_eq!(
            chunk_retry_delay(&err, 2),
            Some(Duration::from_millis(2000))
        );
        assert_eq!(chunk_retry_delay(&err, 3), None);
    }

    #[test]
    fn retries_short_flood_waits_and_stops_on_long_ones() {
        assert_eq!(
            chunk_retry_delay(&Error::Flood(0), 0),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            chunk_retry_delay(&Error::Flood(12), 0),
            Some(Duration::from_secs(12))
        );
        assert_eq!(chunk_retry_delay(&Error::Flood(61), 0), None);
    }

    #[test]
    fn does_not_retry_non_transient_errors() {
        assert_eq!(chunk_retry_delay(&Error::SignedOut, 0), None);
        assert_eq!(chunk_retry_delay(&Error::Invalid("bad".into()), 0), None);
    }

    #[test]
    fn detects_common_mime_types_and_defaults_to_octet_stream() {
        assert_eq!(mime_for("report.PDF"), "application/pdf");
        assert_eq!(mime_for("photo.jpg"), "image/jpeg");
        assert_eq!(mime_for("clip.mp4"), "video/mp4");
        assert_eq!(mime_for("part.bin"), "application/octet-stream");
        assert_eq!(mime_for("README"), "application/octet-stream");
    }
}
