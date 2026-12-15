//! Kick's chat, read only: the live chat over Kick's Centrifugo websocket, a REST poll when the websocket keeps
//! failing, and the chat of a past broadcast for the replay ([`crate::vodchat::ChatReplay`]).
//!
//! The live handshake (as the site does it):
//! 1. `POST web.kick.com/api/v1/realtime/connection` names the provider and its address (Centrifugo today; Pusher,
//!    the old one, is not spoken here: the chat falls back to polling).
//! 2. `POST web.kick.com/api/v1/realtime/auth/connection` gives a connection token (a JWT, never logged).
//! 3. On the websocket: `connect` with the token, `subscribe` to `chatrooms.{chatroom_id}.v2`. A frame may hold
//!    several JSON commands, one per line; an empty object is Centrifugo's ping and is answered with one. The
//!    connection expires after its `ttl`, so it is made again a minute before.
//!
//! Messages come as `App\Events\ChatMessageEvent` pushes whose `data` is a JSON string: `content` with emotes as
//! `[emote:id:name]`, the sender's colour and badges (`badges_v2`, pictures). Deleted messages, bans and a cleared
//! chat come as their own events; any other event is ignored.
//!
//! REST: `kick.com/api/v2/channels/{channel_id}/messages` gives the newest 25 (newest first); with
//! `?start_time=<ISO>` it gives a window of about five seconds from then, oldest first, also for past broadcasts.

use crate::chatmsg::{add_text_segments, readable_color, valid_color, Badge, ChatMessage, EmoteProvider, EmoteSegment, Reply, Segment, DEFAULT_COLOR};
use crate::emotes::EmoteKind;
use crate::favorites::parse_iso_ms;
use crate::http::Agent;
use crate::kick::{self, num, text, SITE, WEB};
use crate::vodchat::{CommentFrom, CommentPage, VodComment};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Websocket attempts that fail in a row before the chat polls REST instead (plan B).
pub const WS_TRIES: u32 = 3;
/// How often the plan B poll asks for the newest messages. It is lossy on a busy chat: each answer holds the
/// newest [`PAGE`] messages only.
pub const POLL_MS: u64 = 2_500;
/// While polling, the websocket is tried again this often.
pub const WS_AGAIN_MS: u64 = 300_000;
/// Wait before the first reconnection; it doubles up to [`RETRY_MAX_MS`].
pub const RETRY_MS: u64 = 1_000;
pub const RETRY_MAX_MS: u64 = 30_000;
/// How long one `start_time` page of the REST chat covers.
pub const WINDOW_MS: u64 = 5_000;
/// Most messages in one REST answer: a full page may have left some out.
pub const PAGE: usize = 25;
/// Windows read at once for a replay's start or jump (enough to reach the position from `BEFORE_S` earlier), and
/// for the next pages.
const START_WINDOWS: u64 = 5;
const NEXT_WINDOWS: u64 = 3;
/// How long a read on the websocket waits, so a stop is noticed.
const READ_MS: u64 = 500;
/// Message ids remembered to drop the ones the history, the websocket and the poll repeat.
const SEEN: usize = 1_000;

/// What the chat reports, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Message(ChatMessage),
    /// A message taken down (its id).
    Deleted(String),
    /// A user banned or timed out (their slug, as [`ChatMessage::login`]): their lines go.
    Banned(String),
    /// The whole chat cleared.
    Cleared,
    /// How the chat is coming now.
    Mode(Mode),
    /// Something that went wrong and was got over (for the log; never holds a token).
    Note(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Websocket,
    Polling,
}

/// One JSON command from Centrifugo.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// The connect reply: seconds until the connection expires, if it does.
    Connected { ttl_s: Option<u64> },
    Subscribed,
    /// Centrifugo's ping: answer with `{}`.
    Ping,
    Event(Event),
    /// A command refused.
    Error(String),
    /// Centrifugo closing the connection.
    Disconnect,
    Other,
}

/// The JSON commands in one websocket frame (one per line).
pub fn parse_frame(frame: &str) -> Vec<Frame> {
    frame.split('\n').map(str::trim).filter(|l| !l.is_empty()).map(|l| serde_json::from_str::<Value>(l).map(|v| frame_of(&v)).unwrap_or(Frame::Other)).collect()
}

fn frame_of(v: &Value) -> Frame {
    let Some(o) = v.as_object() else { return Frame::Other };
    if o.is_empty() {
        return Frame::Ping;
    }
    if let Some(e) = o.get("error") {
        return Frame::Error(format!("{} {}", num(&e["code"]), text(&e["message"])));
    }
    if let Some(c) = o.get("connect") {
        return Frame::Connected { ttl_s: c["expires"].as_bool().unwrap_or(false).then(|| num(&c["ttl"])).filter(|&t| t > 0) };
    }
    if o.contains_key("subscribe") {
        return Frame::Subscribed;
    }
    if o.contains_key("disconnect") {
        return Frame::Disconnect;
    }
    if let Some(p) = o.get("push") {
        if p.get("disconnect").is_some() {
            return Frame::Disconnect;
        }
        let d = &p["pub"]["data"];
        let data = match &d["data"] {
            Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
            other => other.clone(),
        };
        if let Some(e) = d["event"].as_str().and_then(|name| event_of(name, &data)) {
            return Frame::Event(e);
        }
    }
    Frame::Other
}

/// A pushed event by its name (`App\Events\ChatMessageEvent`, …); `None` for the ones the chat does not show.
pub fn event_of(name: &str, data: &Value) -> Option<Event> {
    match name.rsplit('\\').next().unwrap_or(name) {
        "ChatMessageEvent" => message_of(data).map(Event::Message),
        "MessageDeletedEvent" => data["message"]["id"].as_str().map(|id| Event::Deleted(id.to_string())),
        "UserBannedEvent" => Some(text(&data["user"]["slug"])).filter(|s| !s.is_empty()).map(Event::Banned),
        "ChatroomClearEvent" => Some(Event::Cleared),
        _ => None,
    }
}

/// One Kick chat message (websocket or REST) as the chat draws it; `None` without an id or a sender.
pub fn message_of(m: &Value) -> Option<ChatMessage> {
    let id = m["id"].as_str().filter(|s| !s.is_empty())?.to_string();
    let s = &m["sender"];
    let login = Some(text(&s["slug"])).filter(|l| !l.is_empty())?;
    let name = Some(text(&s["username"])).filter(|n| !n.is_empty()).unwrap_or_else(|| login.clone());
    let raw_color = s["identity"]["color"].as_str().and_then(valid_color);
    let color = raw_color.as_deref().map(readable_color).unwrap_or_else(|| DEFAULT_COLOR.to_string());
    // The badges the sender picked to show (pictures), in Kick's order; Badge carries the name and the address.
    let mut picked: Vec<&Value> = s["identity"]["badges_v2"].as_array().into_iter().flatten().filter(|b| b["selected"].as_bool().unwrap_or(false) && b["image_url"].is_string()).collect();
    picked.sort_by_key(|b| num(&b["sort_order"]));
    let badges = picked.iter().map(|b| Badge { set_id: text(&b["name"]), version: text(&b["image_url"]) }).collect();
    // `metadata` is an object over the websocket and a JSON string over REST.
    let meta = match &m["metadata"] {
        Value::String(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        other => other.clone(),
    };
    let reply = (m["type"].as_str() == Some("reply")).then(|| Reply {
        parent_msg_id: text(&meta["original_message"]["id"]),
        parent_user_login: text(&meta["original_sender"]["username"]).to_lowercase(),
        parent_display_name: text(&meta["original_sender"]["username"]),
        parent_msg_body: text(&meta["original_message"]["content"]),
    });
    let at = m["created_at"].as_str().map(parse_iso_ms).filter(|&t| t > 0);
    let room = if m["chatroom_id"].is_null() { &m["chat_id"] } else { &m["chatroom_id"] };
    Some(ChatMessage {
        id,
        channel: num(room).to_string(),
        login,
        display_name: name.clone(),
        shown_name: name,
        color,
        raw_color,
        badges,
        parts: content_parts(m["content"].as_str().unwrap_or("")),
        is_action: false,
        action_color: None,
        reply,
        bits: None,
        user_id: Some(num(&s["id"])).filter(|&i| i > 0).map(|i| i.to_string()),
        tmi_sent_ts: at,
    })
}

/// A message's text in parts: Kick's `[emote:id:name]` as emotes (their picture on Kick's CDN), the rest text and
/// links. A tag that is not well formed stays text.
/// "Fancy text" (𝖆𝖌𝖎𝖓, 𝐛𝐨𝐥𝐝, 𝟏𝟐𝟑: Unicode's Mathematical Alphanumeric Symbols, which the app's font does not have)
/// as the plain letters and digits it stands for, so chat shows words instead of empty boxes. Greek is left as it is.
pub fn plain_letters(s: &str) -> std::borrow::Cow<'_, str> {
    fn plain(c: char) -> Option<char> {
        let n = c as u32;
        let i = match n {
            // (13 styles of A-Z then a-z; the unassigned holes never come)
            0x1D400..=0x1D6A3 => (n - 0x1D400) % 52,
            0x1D6A4 => return Some('i'),
            0x1D6A5 => return Some('j'),
            0x1D7CE..=0x1D7FF => return char::from_u32('0' as u32 + (n - 0x1D7CE) % 10),
            _ => return None,
        };
        char::from_u32(if i < 26 { 'A' as u32 + i } else { 'a' as u32 + i - 26 })
    }
    if !s.chars().any(|c| plain(c).is_some()) {
        return std::borrow::Cow::Borrowed(s);
    }
    std::borrow::Cow::Owned(s.chars().map(|c| plain(c).unwrap_or(c)).collect())
}

pub fn content_parts(content: &str) -> Vec<Segment> {
    let none = HashMap::new();
    let mut parts = Vec::new();
    let plain = plain_letters(content);
    let mut rest = plain.as_ref();
    while let Some(at) = rest.find("[emote:") {
        let tail = &rest[at + 7..];
        let tag = tail.find(']').map(|end| &tail[..end]).and_then(|t| t.split_once(':')).filter(|(id, name)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !name.is_empty() && !name.contains('['));
        let Some((id, name)) = tag else {
            add_text_segments(&mut parts, &rest[..at + 7], &none);
            rest = tail;
            continue;
        };
        add_text_segments(&mut parts, &rest[..at], &none);
        parts.push(Segment::Emote(EmoteSegment {
            name: name.to_string(),
            url: kick::emote_url(id.parse().unwrap_or(0)),
            animated: false,
            twitch_id: Some(id.to_string()),
            provider: EmoteProvider::Kick,
        }));
        rest = &tail[id.len() + 1 + name.len() + 1..];
    }
    add_text_segments(&mut parts, rest, &none);
    // Neighbouring text runs (a malformed tag) joined.
    let mut out: Vec<Segment> = Vec::with_capacity(parts.len());
    for p in parts {
        match (out.last_mut(), p) {
            (Some(Segment::Text(a)), Segment::Text(b)) => a.push_str(&b),
            (_, p) => out.push(p),
        }
    }
    out
}

/// A REST answer's messages, oldest first. Without `start_time` the newest come first, and `created_at` has whole
/// seconds, so the answer is read backwards before sorting (the order inside a second is Kick's; `message_ref` is
/// the sender's clock and does not keep it).
pub fn parse_messages(v: &Value) -> Vec<ChatMessage> {
    let mut raw: Vec<&Value> = v["data"]["messages"].as_array().into_iter().flatten().collect();
    if raw.len() > 1 && created(raw[0]) > created(raw[raw.len() - 1]) {
        raw.reverse();
    }
    let mut ms: Vec<ChatMessage> = raw.into_iter().filter_map(message_of).collect();
    ms.sort_by_key(|m| m.tmi_sent_ts.unwrap_or(0));
    ms
}

fn created(m: &Value) -> u64 {
    m["created_at"].as_str().map(parse_iso_ms).unwrap_or(0)
}

/// Which of Kick's emotes are the channel's own and which the platform's (the live chat settings' kinds).
#[derive(Debug, Clone, Default)]
pub struct ChannelEmotes {
    own: HashSet<String>,
    platform: HashSet<String>,
}

impl ChannelEmotes {
    /// From [`kick::emote_sets`]: the set with the channel's id is its own; Global and Emoji are Kick's.
    pub fn of(sets: &[kick::EmoteSet], channel_id: u64) -> ChannelEmotes {
        let mut e = ChannelEmotes::default();
        for s in sets {
            let into = if s.id == channel_id.to_string() {
                &mut e.own
            } else if s.id.parse::<u64>().is_err() {
                &mut e.platform
            } else {
                continue;
            };
            into.extend(s.emotes.iter().map(|x| x.id.to_string()));
        }
        e
    }

    /// An emote's kind: the channel's, Kick's own (the "Twitch" slot of the settings) or another channel's. Not
    /// known (the sets did not come): Kick's.
    pub fn kind(&self, id: &str) -> EmoteKind {
        if self.own.contains(id) {
            EmoteKind::Channel
        } else if self.platform.contains(id) || (self.own.is_empty() && self.platform.is_empty()) {
            EmoteKind::Twitch
        } else {
            EmoteKind::Other
        }
    }
}

/// An ISO time for `start_time` (`2026-12-11T23:40:00.000Z`).
pub fn iso_of(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, day_s) = ((secs / 86_400) as i64, secs % 86_400);
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", day_s / 3600, day_s / 60 % 60, day_s % 60, ms % 1000)
}

/// A replay page from the messages read (in order, repeats dropped): their second in the video, where to read
/// from next (the cursor) and how far it covers. `length_s`: the video's length (`None` while it is recorded: then
/// the page ends at `now_ms`, and the replay asks again every `GROWING_MS`).
pub fn page_of(msgs: Vec<ChatMessage>, start_ms: u64, next_ms: u64, length_s: Option<u64>, now_ms: u64) -> CommentPage {
    let mut ids = HashSet::new();
    let comments = msgs
        .into_iter()
        .filter(|m| ids.insert(m.id.clone()))
        .filter_map(|m| m.tmi_sent_ts.filter(|&t| t >= start_ms).map(|t| VodComment { at: (t - start_ms) / 1000, message: m }))
        .collect();
    let done = match length_s {
        Some(l) => next_ms > start_ms + l * 1000,
        None => next_ms >= now_ms,
    };
    let reach = next_ms.min(now_ms).saturating_sub(start_ms) / 1000;
    CommentPage { comments, next: (!done).then(|| next_ms.to_string()), reach: Some(reach) }
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

/// Where `realtime/connection` sends the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub provider: String,
    pub url: String,
}

/// The provider and address from a `realtime/connection` answer, Centrifugo first.
pub fn parse_endpoint(v: &Value) -> Option<Endpoint> {
    let conns: Vec<Endpoint> = v["data"]["connections"].as_array().into_iter().flatten().map(|c| Endpoint { provider: text(&c["provider"]), url: text(&c["credentials"]["url"]) }).collect();
    conns.iter().find(|e| e.provider == "centrifugo" && e.url.starts_with("wss://")).or(conns.first()).cloned()
}

/// A fresh client id (a v4-shaped uuid; it only has to be different each time).
fn client_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let a = h.finish();
    h.write_u64(a);
    let b = h.finish();
    let x = ((a as u128) << 64) | b as u128;
    let s = format!("{x:032x}");
    format!("{}-{}-4{}-8{}-{}", &s[0..8], &s[8..12], &s[13..16], &s[17..20], &s[20..32])
}

/// Where the chat of the client `id` is.
pub fn endpoint(agent: &Agent, id: &str) -> anyhow::Result<Endpoint> {
    let body = json!({"client": {"id": id, "type": "web"}, "capabilities": {"accepted_providers": [{"provider": "pusher"}, {"provider": "centrifugo"}]}});
    let v = kick::post_json(agent, &format!("{WEB}/api/v1/realtime/connection"), &body)?;
    parse_endpoint(&v).ok_or_else(|| anyhow::anyhow!("Kick: no realtime connection offered"))
}

/// The connection token of the client `id` (a JWT: never logged).
fn token(agent: &Agent, id: &str) -> anyhow::Result<String> {
    let v = kick::post_json(agent, &format!("{WEB}/api/v1/realtime/auth/connection"), &json!({"client_id": id}))?;
    v["data"]["token"].as_str().filter(|t| !t.is_empty()).map(str::to_string).ok_or_else(|| anyhow::anyhow!("Kick: no realtime token"))
}

/// The newest messages of a channel (its id, not the chatroom's), oldest first.
pub fn recent(agent: &Agent, channel_id: u64) -> anyhow::Result<Vec<ChatMessage>> {
    Ok(parse_messages(&kick::get_found(agent, &format!("{SITE}/api/v2/channels/{channel_id}/messages"))?))
}

/// [`recent`] past Kick's CDN, which keeps the answer 10 s (`max-age=10`): plan B asks every [`POLL_MS`].
pub fn recent_fresh(agent: &Agent, channel_id: u64) -> anyhow::Result<Vec<ChatMessage>> {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    Ok(parse_messages(&kick::get_found(agent, &format!("{SITE}/api/v2/channels/{channel_id}/messages?t={t}"))?))
}

/// The messages of the window from `from_ms`, oldest first.
pub fn window(agent: &Agent, channel_id: u64, from_ms: u64) -> anyhow::Result<Vec<ChatMessage>> {
    Ok(parse_messages(&kick::get_found(agent, &format!("{SITE}/api/v2/channels/{channel_id}/messages?start_time={}", iso_of(from_ms)))?))
}

/// A page of a past broadcast's chat for [`crate::vodchat::ChatReplay`]: `start_ms` when the broadcast started,
/// `from` a second in it (a start or a jump) or the cursor of the page before. A full window (a busy chat) is read
/// on from its last second; a few windows at a time, more for a start or a jump.
pub fn replay_page(agent: &Agent, channel_id: u64, start_ms: u64, from: &CommentFrom, length_s: Option<u64>) -> anyhow::Result<CommentPage> {
    let (mut at, windows) = match from {
        CommentFrom::Offset(s) => (start_ms + s * 1000, START_WINDOWS),
        CommentFrom::Cursor(c) => (c.parse().unwrap_or(start_ms), NEXT_WINDOWS),
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let end = length_s.map_or(now, |l| start_ms + l * 1000);
    let mut msgs = Vec::new();
    for _ in 0..windows {
        let got = window(agent, channel_id, at)?;
        let full = got.len() >= PAGE;
        let last = got.last().and_then(|m| m.tmi_sent_ts);
        msgs.extend(got);
        at = match last {
            Some(l) if full => l.max(at + 1000),
            _ => at + WINDOW_MS,
        };
        if at >= end {
            break;
        }
    }
    Ok(page_of(msgs, start_ms, at, length_s, now))
}

/// Ids seen lately (the history, the websocket and the poll overlap).
#[derive(Default)]
struct Seen {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl Seen {
    fn add(&mut self, id: &str) -> bool {
        if !self.ids.insert(id.to_string()) {
            return false;
        }
        self.order.push_back(id.to_string());
        if self.order.len() > SEEN {
            if let Some(old) = self.order.pop_front() {
                self.ids.remove(&old);
            }
        }
        true
    }
}

/// Hands `e` over unless it repeats a message; false once the chat should stop.
fn hand(e: Event, seen: &mut Seen, on: &mut dyn FnMut(Event) -> bool) -> bool {
    if let Event::Message(m) = &e {
        if !seen.add(&m.id) {
            return true;
        }
    }
    on(e)
}

/// Sleeps `ms`, waking early on a stop; false when stopped.
fn wait(ms: u64, stop: &AtomicBool) -> bool {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        if stop.load(Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100.min(ms)));
    }
    !stop.load(Relaxed)
}

enum Session {
    Stopped,
    /// It was subscribed and then ended (expired, closed): connect again at once.
    Ended,
    /// Kick offered another provider (Pusher): poll instead.
    Unsupported(String),
}

fn session(agent: &Agent, chatroom_id: u64, stop: &AtomicBool, seen: &mut Seen, on: &mut dyn FnMut(Event) -> bool) -> anyhow::Result<Session> {
    use tungstenite::{stream::MaybeTlsStream, Message};
    let id = client_id();
    let ep = endpoint(agent, &id)?;
    if ep.provider != "centrifugo" {
        return Ok(Session::Unsupported(ep.provider));
    }
    let tok = token(agent, &id)?;
    let (mut ws, _) = tungstenite::connect(ep.url.as_str()).map_err(|e| anyhow::anyhow!("websocket: {e}"))?;
    let timeout = Some(Duration::from_millis(READ_MS));
    match ws.get_mut() {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(timeout)?,
        MaybeTlsStream::Rustls(s) => s.sock.set_read_timeout(timeout)?,
        _ => {}
    }
    let hello = format!("{}\n{}", json!({"id": 1, "connect": {"token": tok, "name": "js"}}), json!({"id": 2, "subscribe": {"channel": format!("chatrooms.{chatroom_id}.v2")}}));
    drop(tok);
    ws.send(Message::text(hello)).map_err(|e| anyhow::anyhow!("websocket: {e}"))?;
    let mut subscribed = false;
    let mut renew_at: Option<Instant> = None;
    let mut heard = Instant::now();
    loop {
        if stop.load(Relaxed) {
            let _ = ws.close(None);
            return Ok(Session::Stopped);
        }
        // Expiring soon, or silent past two pings (25 s each): connect again.
        if renew_at.is_some_and(|t| Instant::now() >= t) || heard.elapsed() > Duration::from_secs(60) {
            let _ = ws.close(None);
            return if subscribed { Ok(Session::Ended) } else { Err(anyhow::anyhow!("websocket: no answer")) };
        }
        let msg = match ws.read() {
            Ok(m) => m,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) if subscribed => {
                on(Event::Note(format!("websocket: {e}")));
                return Ok(Session::Ended);
            }
            Err(e) => return Err(anyhow::anyhow!("websocket: {e}")),
        };
        heard = Instant::now();
        let text = match msg {
            Message::Text(t) => t.to_string(),
            Message::Close(_) if subscribed => return Ok(Session::Ended),
            Message::Close(_) => return Err(anyhow::anyhow!("websocket: closed")),
            _ => continue,
        };
        for f in parse_frame(&text) {
            match f {
                Frame::Connected { ttl_s } => renew_at = ttl_s.map(|t| Instant::now() + Duration::from_secs(t.saturating_sub(60).max(30))),
                Frame::Subscribed => {
                    subscribed = true;
                    if !on(Event::Mode(Mode::Websocket)) {
                        return Ok(Session::Stopped);
                    }
                }
                Frame::Ping => ws.send(Message::text("{}")).map_err(|e| anyhow::anyhow!("websocket: {e}"))?,
                Frame::Event(e) => {
                    if !hand(e, seen, on) {
                        let _ = ws.close(None);
                        return Ok(Session::Stopped);
                    }
                }
                Frame::Error(e) => anyhow::bail!("Centrifugo: {e}"),
                Frame::Disconnect if subscribed => return Ok(Session::Ended),
                Frame::Disconnect => anyhow::bail!("Centrifugo: disconnected"),
                Frame::Other => {}
            }
        }
    }
}

/// Plan B: the newest messages every [`POLL_MS`] for `for_ms`; false once stopped.
fn poll(agent: &Agent, channel_id: u64, stop: &AtomicBool, seen: &mut Seen, on: &mut dyn FnMut(Event) -> bool, for_ms: u64) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(for_ms) {
        if !wait(POLL_MS, stop) {
            return false;
        }
        match recent_fresh(agent, channel_id) {
            Ok(ms) => {
                for m in ms {
                    if !hand(Event::Message(m), seen, on) {
                        return false;
                    }
                }
            }
            Err(e) => {
                if !on(Event::Note(format!("poll: {e:#}"))) {
                    return false;
                }
            }
        }
    }
    true
}

/// Runs a live chat until `stop` or until `on` returns false: the newest messages first, then the websocket,
/// reconnecting with a growing wait; after [`WS_TRIES`] failures in a row (or another provider) it polls REST and
/// tries the websocket again every [`WS_AGAIN_MS`].
pub fn run(agent: &Agent, chatroom_id: u64, channel_id: u64, stop: &AtomicBool, on: &mut dyn FnMut(Event) -> bool) {
    let mut seen = Seen::default();
    match recent(agent, channel_id) {
        Ok(ms) => {
            for m in ms {
                if !hand(Event::Message(m), &mut seen, on) {
                    return;
                }
            }
        }
        Err(e) => {
            if !on(Event::Note(format!("history: {e:#}"))) {
                return;
            }
        }
    }
    let mut fails = 0;
    let mut backoff = RETRY_MS;
    while !stop.load(Relaxed) {
        if fails >= WS_TRIES {
            if !on(Event::Mode(Mode::Polling)) || !poll(agent, channel_id, stop, &mut seen, on, WS_AGAIN_MS) {
                return;
            }
            // One more websocket try; another failure goes back to polling.
            fails = WS_TRIES - 1;
            continue;
        }
        match session(agent, chatroom_id, stop, &mut seen, on) {
            Ok(Session::Stopped) => return,
            Ok(Session::Ended) => {
                fails = 0;
                backoff = RETRY_MS;
                if !wait(RETRY_MS, stop) {
                    return;
                }
            }
            Ok(Session::Unsupported(p)) => {
                fails = WS_TRIES;
                if !on(Event::Note(format!("realtime provider {p:?} not supported: polling"))) {
                    return;
                }
            }
            Err(e) => {
                fails += 1;
                if !on(Event::Note(format!("{e:#}"))) || !wait(backoff, stop) {
                    return;
                }
                backoff = (backoff * 2).min(RETRY_MAX_MS);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn frames() -> Vec<Frame> {
        let raw: Vec<String> = serde_json::from_str(&fixture("kick_chat_ws.json")).unwrap();
        raw.iter().flat_map(|f| parse_frame(f)).collect()
    }

    fn messages(fs: &[Frame]) -> Vec<&ChatMessage> {
        fs.iter().filter_map(|f| if let Frame::Event(Event::Message(m)) = f { Some(m) } else { None }).collect()
    }

    #[test]
    fn handshake_replies_and_ping() {
        let fs = frames();
        assert_eq!(fs[0], Frame::Connected { ttl_s: Some(2699) });
        assert_eq!(fs[1], Frame::Subscribed);
        assert!(fs.contains(&Frame::Ping));
        assert!(fs.contains(&Frame::Error("103 permission denied".into())));
        assert_eq!(fs.last(), Some(&Frame::Disconnect));
        assert_eq!(parse_frame("not json"), vec![Frame::Other]);
        assert_eq!(parse_frame(""), Vec::<Frame>::new());
    }

    #[test]
    fn several_commands_in_one_frame() {
        let raw: Vec<String> = serde_json::from_str(&fixture("kick_chat_ws.json")).unwrap();
        assert_eq!(parse_frame(&raw[2]).len(), 2);
        let fs = frames();
        let ms = messages(&fs);
        assert_eq!(ms.len(), 4);
        assert_eq!(ms[0].id, "00000000-0000-4000-8000-000000000001");
        assert_eq!(ms[1].id, "00000000-0000-4000-8000-000000000002");
    }

    #[test]
    fn chat_message_sender_colour_badges_and_emotes() {
        let fs = frames();
        let ms = messages(&fs);
        let m = ms[0];
        assert_eq!(m.login, "viewer-1");
        assert_eq!(m.shown_name, "Viewer_1");
        assert_eq!(m.user_id.as_deref(), Some("2001"));
        assert_eq!(m.channel, "1000");
        assert_eq!(m.raw_color.as_deref(), Some("#e9113c"));
        assert_eq!(m.tmi_sent_ts, Some(parse_iso_ms("2026-12-12T23:52:09Z")));
        // The selected badges in Kick's order (the one not selected left out), as pictures.
        let b: Vec<(&str, &str)> = m.badges.iter().map(|b| (b.set_id.as_str(), b.version.as_str())).collect();
        assert_eq!(b, vec![("level", "https://ext.cdn.kick.com/chat/badges/36_level.png"), ("ChannelBadge", "https://ext.cdn.kick.com/chat/badges/channel_badge.png")]);
        match &m.parts[..] {
            [Segment::Emote(e)] => {
                assert_eq!((e.name.as_str(), e.twitch_id.as_deref(), &e.provider), ("KEKW", Some("37226"), &EmoteProvider::Kick));
                assert_eq!(e.url, kick::emote_url(37226));
            }
            p => panic!("{p:?}"),
        }
        // No colour: the default; black is made readable.
        assert_eq!(ms[3].color, DEFAULT_COLOR);
        assert_ne!(ms[2].color, "#000000");
    }

    #[test]
    fn text_emotes_links_and_emoji_in_order() {
        let fs = frames();
        let m = messages(&fs)[2];
        assert!(m.badges.len() == 1);
        assert!(matches!(&m.parts[0], Segment::Text(t) if t == "nice "));
        assert!(matches!(&m.parts[1], Segment::Emote(e) if e.name == "goldenLaugh" && e.twitch_id.as_deref() == Some("5747996")));
        assert!(matches!(&m.parts[2], Segment::Text(t) if t == " see "));
        assert!(matches!(&m.parts[3], Segment::Link(l) if l == "kick.com/x"));
        assert!(matches!(&m.parts[4], Segment::Text(t) if t.contains('\u{1F602}')));
    }

    #[test]
    fn reply_metadata() {
        let fs = frames();
        let r = messages(&fs)[3].reply.clone().expect("a reply");
        assert_eq!((r.parent_display_name.as_str(), r.parent_user_login.as_str(), r.parent_msg_body.as_str()), ("Viewer_2", "viewer_2", "good game"));
    }

    #[test]
    fn deleted_banned_cleared_and_unknown_events() {
        let fs = frames();
        assert!(fs.contains(&Frame::Event(Event::Deleted("00000000-0000-4000-8000-000000000002".into()))));
        assert!(fs.contains(&Frame::Event(Event::Banned("viewer-3".into()))));
        assert!(fs.contains(&Frame::Event(Event::Cleared)));
        // A pinned message is not drawn.
        assert_eq!(fs.iter().filter(|f| **f == Frame::Other).count(), 1);
    }

    #[test]
    fn fancy_letters_read_as_plain_text() {
        // (seen in a live chat on 2026-12-13: bold fraktur, drawn as empty boxes)
        assert_eq!(plain_letters("\u{1D586}\u{1D58C}\u{1D58E}\u{1D593} \u{1D400}\u{1D433} \u{1D7CF}\u{1D7FF} \u{1D6A4}"), "agin Az 19 i");
        assert!(matches!(plain_letters("plain ✓ ⛲"), std::borrow::Cow::Borrowed(_)));
        assert_eq!(content_parts("\u{1D41B}[emote:1:A]"), vec![Segment::Text("b".into()), content_parts("[emote:1:A]")[0].clone()]);
    }

    #[test]
    fn malformed_emote_tags_stay_text() {
        let p = content_parts("a [emote:x:y] b [emote:12:] c [emote:5:ok");
        assert_eq!(p, vec![Segment::Text("a [emote:x:y] b [emote:12:] c [emote:5:ok".into())]);
        let p = content_parts("[emote:1:A][emote:2:B]");
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn rest_messages_oldest_first_with_string_metadata() {
        let v: Value = serde_json::from_str(&fixture("kick_chat_messages.json")).unwrap();
        let ms = parse_messages(&v);
        // Newest first in the answer, two in the same second: oldest first, the same second in Kick's order.
        let ids: Vec<&str> = ms.iter().map(|m| &m.id[m.id.len() - 1..]).collect();
        assert_eq!(ids, vec!["5", "6", "8", "7"]);
        assert_eq!(ms[0].channel, "1000");
        assert_eq!(ms[1].badges.len(), 1);
        assert!(matches!(&ms[1].parts[0], Segment::Emote(e) if e.name == "KEKW"));
        assert_eq!(ms[3].tmi_sent_ts, Some(parse_iso_ms("2026-12-11T23:40:04Z")));
        // Oldest first already (a start_time answer): kept as it is.
        let mut v2 = v.clone();
        v2["data"]["messages"].as_array_mut().unwrap().reverse();
        let ids2: Vec<String> = parse_messages(&v2).iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids2, ms.iter().map(|m| m.id.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn endpoint_prefers_centrifugo_and_takes_pusher() {
        let v = json!({"data": {"connections": [{"provider": "pusher", "credentials": {"url": "wss://ws.example/app/key"}}, {"provider": "centrifugo", "credentials": {"url": "wss://realtime.example/connection/websocket"}}]}});
        assert_eq!(parse_endpoint(&v).unwrap().provider, "centrifugo");
        let v = json!({"data": {"connections": [{"provider": "pusher", "credentials": {"url": "wss://ws.example/app/key"}}]}});
        assert_eq!(parse_endpoint(&v).unwrap().provider, "pusher");
        assert_eq!(parse_endpoint(&json!({"data": {}})), None);
    }

    #[test]
    fn iso_round_trip() {
        for s in ["2026-12-11T23:40:00.000Z", "1970-01-01T00:00:00.000Z", "2024-02-29T12:34:56.789Z", "2000-03-01T00:00:01.000Z"] {
            assert_eq!(iso_of(parse_iso_ms(s)), s);
        }
    }

    #[test]
    fn client_ids_differ() {
        let (a, b) = (client_id(), client_id());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
    }

    #[test]
    fn replay_pages_from_windows() {
        let v: Value = serde_json::from_str(&fixture("kick_chat_messages.json")).unwrap();
        let start = parse_iso_ms("2026-12-11T23:30:00Z");
        let from = parse_iso_ms("2026-12-11T23:40:00Z");
        let later = from + 3_600_000;
        let mut ms = parse_messages(&v);
        ms.push(ms[0].clone());
        let p = page_of(ms, start, from + WINDOW_MS, Some(3600), later);
        let at: Vec<u64> = p.comments.iter().map(|c| c.at).collect();
        assert_eq!(at, vec![600, 602, 604, 604], "the repeat dropped");
        assert_eq!(p.next, Some((from + WINDOW_MS).to_string()));
        assert_eq!(p.reach, Some(605));
        // Past the end: no next page.
        let p = page_of(Vec::new(), start, from + WINDOW_MS, Some(600), later);
        assert_eq!((p.next, p.reach), (None, Some(605)));
        // Still recorded: it ends now, and covers up to now only.
        let p = page_of(Vec::new(), start, from + WINDOW_MS, None, from + 2_000);
        assert_eq!((p.next, p.reach), (None, Some(602)));
        let p = page_of(Vec::new(), start, from + WINDOW_MS, None, later);
        assert!(p.next.is_some());
    }

    #[test]
    fn channel_emote_kinds() {
        let e = |id| kick::Emote { id, name: String::new(), subscribers_only: false };
        let sets = vec![
            kick::EmoteSet { id: "42".into(), name: "chan".into(), emotes: vec![e(1)] },
            kick::EmoteSet { id: "Global".into(), name: "Global".into(), emotes: vec![e(2)] },
            kick::EmoteSet { id: "Emoji".into(), name: "Emojis".into(), emotes: vec![e(3)] },
        ];
        let k = ChannelEmotes::of(&sets, 42);
        assert_eq!((k.kind("1"), k.kind("2"), k.kind("3"), k.kind("9")), (EmoteKind::Channel, EmoteKind::Twitch, EmoteKind::Twitch, EmoteKind::Other));
        assert_eq!(ChannelEmotes::default().kind("9"), EmoteKind::Twitch);
    }

    /// `cargo test -p ok-core centrifugo::tests::online -- --ignored --nocapture`: the busiest live channel's chat
    /// for ten seconds over the websocket, and a REST window.
    #[test]
    #[ignore]
    fn online() {
        let agent = crate::http::agent("octane-kick-test");
        let live = kick::livestreams(&agent, None, 1, 1).unwrap();
        let slug = live.streams[0].slug.clone();
        let ch = kick::channel(&agent, &slug).unwrap().unwrap();
        let stop = AtomicBool::new(false);
        let t0 = Instant::now();
        let (mut n, mut mode) = (0, None);
        run(&agent, ch.chatroom_id.unwrap(), ch.id, &stop, &mut |e| {
            match e {
                Event::Message(_) => n += 1,
                Event::Mode(m) => mode = Some(m),
                Event::Note(s) => eprintln!("note: {s}"),
                _ => {}
            }
            t0.elapsed() < Duration::from_secs(10)
        });
        eprintln!("{n} messages, {mode:?}");
        assert_eq!(mode, Some(Mode::Websocket));
        assert!(n > 25, "only the history came");
        let w = window(&agent, ch.id, crate::favorites::parse_iso_ms(&iso_of(now_ms() - 60_000))).unwrap();
        eprintln!("window: {}", w.len());
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
    }
}
