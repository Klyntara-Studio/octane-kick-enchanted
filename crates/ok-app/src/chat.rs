// Copied from octane-twitch crates/ot-app/src/chat.rs @707dd4c
//! The live player's chat (bolli chat/panel.ts, Twitch's TV app): 480 wide at the right of the 1440-wide video,
//! "Welcome to the chat room!" first, the rows from the top and, once they fill the panel, the newest at the
//! bottom. Kick's chat (ok_core::centrifugo: the websocket, REST polling as plan B; read only) runs on a worker with
//! the channel's emote sets; deleted messages, banned users' lines and a cleared chat go away as Kick says.
//! Emotes are Kick's pictures (files.kick.com), emoji Twemoji pictures. Where it goes and how it looks are the live chat settings (bolli chat-choice.ts,
//! chat-settings.ts: `Look`, `chatlayout`): Twitch's column at either side, rows over the video (one panel, bubbles or
//! the text alone), a strip as a band, a ticker or one message at a time; its size, times, senders' pictures, old
//! messages fading, and each kind of emote as a picture, as its word or left out.

use crate::chatlayout::{self, ChatLayout, Flow, Rect};
use crate::prefs::{ChatBackground, ChatEmotesMode, EmoteDisplay, Prefs};
use crate::ui::gfx::{alpha, rgba, Color, Gfx};
use crate::ui::images::Images;
use crate::ui::text::{Text, Weight};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;
use ok_core::emotes::EmoteKind;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use ok_core::centrifugo::{self, ChannelEmotes, Event, Mode};
use ok_core::chatmsg::{ChatMessage, EmoteProvider, Segment};
use ok_core::i18n::{tr, trf};

const PAD: f32 = 20.0;
const PX: i32 = 22;
const LINE_H: f32 = 32.0;
const EMOTE_H: f32 = 30.0;
/// bolli types.ts KEPT
const KEPT: usize = 150;
const MAX_AVATARS: usize = 2000;
#[allow(dead_code)] // Senders' pictures: Kick's chat messages do not carry them (pending).
const MAX_AVATAR_PENDING: usize = 500;

const WELCOME: &str = "Welcome to the chat room!";

#[derive(Clone)]
enum Part {
    Text(String),
    /// Always a picture (Twemoji).
    Emoji(String),
    Emote { url: String, name: String, kind: EmoteKind },
}

#[derive(Clone)]
struct Line {
    id: String,
    login: String,
    name: String,
    color: Color,
    /// The sender's badges' pictures (bolli assets.ts), drawn before the name.
    badges: Vec<String>,
    parts: Vec<Part>,
    /// A notice of Twitch's (subs, raids, the welcome), drawn muted without a name.
    system: bool,
    /// The sender's user id (their picture), when sent (ms: Twitch's tmi-sent-ts) and when it came (fading).
    user: String,
    at: u64,
    came: Instant,
    /// Its place in the order lines came (strips take them by it).
    seq: usize,
    /// When it answers another message: who wrote that one and what it said (drawn as a muted line above).
    reply: Option<(String, String)>,
}

impl Line {
    /// A notice of Twitch's or the app's own, muted, without a name.
    fn system(text: &str) -> Line {
        Line {
            id: String::new(),
            login: String::new(),
            name: String::new(),
            color: 0,
            badges: Vec::new(),
            parts: if text.is_empty() { Vec::new() } else { vec![Part::Text(text.into())] },
            system: true,
            user: String::new(),
            at: now_ms(),
            came: Instant::now(),
            seq: 0,
            reply: None,
        }
    }
}

enum Up {
    Line(Line),
    CanSend(bool),
    Delete(String),
    Clear(Option<String>),
    /// Senders' pictures (user id -> address, '' none).
    #[allow(dead_code)] // Kick's chat messages do not carry the senders' pictures (pending).
    Avatars(HashMap<String, String>),
}

/// What a line looks like at the panel's width: runs of text and emotes per row.
enum Item {
    Text(String, f32, Color, Weight, i32),
    /// An emote, emoji or badge: address, x, width, height.
    Pic(String, f32, f32, f32),
    /// The sender's picture: user id, x, size.
    Avatar(String, f32, f32),
}

struct Shown {
    line: Line,
    rows: Vec<Vec<Item>>,
    /// Its widest row.
    width: f32,
    /// Laid out with emotes not loaded yet (their width guessed): laid out again once they come.
    guessed: bool,
}

pub struct ChatPanel {
    stop: Arc<AtomicBool>,
    rx: Receiver<Up>,
    out: Sender<(String, Option<String>)>,
    /// Whether this account can post to the chat from the TV (its token has chat:edit); None while asked.
    pub can_send: Option<bool>,
    /// A past broadcast's chat (bolli chat/replay.ts): the video's position (ms) and whether it plays.
    replay: Option<(Arc<AtomicU64>, Arc<AtomicBool>)>,
    shown: VecDeque<Shown>,
    pub channel: String,
    /// Senders' pictures known, and whether the look shows them (the worker asks for them only then).
    avatars: HashMap<String, String>,
    want_avatars: Arc<AtomicBool>,
    key: Option<LayoutKey>,
    seq: usize,
    ticker: Ticker,
    /// The last message a ticker took; one at a time: the one showing and since when.
    ticked: usize,
    one: Option<(usize, Instant)>,
    last_draw: Instant,
    /// Choosing a message to reply to: the one picked (its `seq`), the newest line still drawn meanwhile (the ones
    /// that come later wait out of sight), the oldest line drawn, and where each message is (for the pointer).
    sel: Option<usize>,
    sel_limit: usize,
    first_seq: usize,
    rects: Vec<(usize, f32, f32, f32, f32)>,
}

impl ChatPanel {
    fn new(stop: Arc<AtomicBool>, rx: Receiver<Up>, out: Sender<(String, Option<String>)>, channel: &str) -> ChatPanel {
        ChatPanel {
            stop,
            rx,
            out,
            can_send: None,
            replay: None,
            shown: VecDeque::new(),
            channel: channel.to_string(),
            avatars: HashMap::new(),
            want_avatars: Arc::new(AtomicBool::new(false)),
            key: None,
            seq: 0,
            ticker: Ticker::default(),
            ticked: 0,
            one: None,
            last_draw: Instant::now(),
            sel: None,
            sel_limit: 0,
            first_seq: 0,
            rects: Vec::new(),
        }
    }
}

/// Senders' pictures asked for on a chat's worker (bolli chat/avatars.ts): the ids seen gathered and asked at most
/// every second, up to 100 at once, only while the look shows pictures.
#[allow(dead_code)] // Kick's chat messages do not carry the senders' pictures (pending).
struct AvatarAsker {
    want: Arc<AtomicBool>,
    pending: Vec<String>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
    last: Instant,
}

#[allow(dead_code)] // Kick's chat messages do not carry the senders' pictures (pending).
impl AvatarAsker {
    fn new(want: Arc<AtomicBool>) -> AvatarAsker {
        AvatarAsker { want, pending: Vec::new(), seen: HashSet::new(), seen_order: VecDeque::new(), last: Instant::now() }
    }

    fn note(&mut self, user: &str) {
        if user.is_empty() || !self.want.load(Relaxed) || self.pending.len() >= MAX_AVATAR_PENDING {
            return;
        }
        if self.seen.insert(user.to_string()) {
            self.seen_order.push_back(user.to_string());
            self.pending.push(user.to_string());
            while self.seen_order.len() > MAX_AVATARS {
                if let Some(old) = self.seen_order.pop_front() {
                    self.seen.remove(&old);
                }
            }
        }
    }
}

/// A Kick message as a line: its badges are their pictures (ok_core::centrifugo::message_of puts the address in
/// `version`), its emotes' kinds from the channel's emote sets.
fn line_of(m: ChatMessage, kinds: &ChannelEmotes) -> Line {
    Line {
        id: m.id,
        login: m.login,
        name: if m.is_action { m.shown_name } else { format!("{}:", m.shown_name) },
        color: hex(&m.color),
        badges: m.badges.iter().filter(|b| b.version.starts_with("https://")).map(|b| b.version.clone()).take(3).collect(),
        parts: parts_of(&m.parts, kinds),
        system: false,
        user: m.user_id.unwrap_or_default(),
        at: m.tmi_sent_ts.unwrap_or_else(now_ms),
        came: Instant::now(),
        seq: 0,
        reply: m.reply.map(|r| (r.parent_display_name, plain_reply_text(&r.parent_msg_body))),
    }
}

/// A replied-to message as plain text: Kick's `[emote:id:name]` codes become the emote's name.
fn plain_reply_text(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("[emote:") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match tail.find(']') {
            Some(j) => {
                out.push_str(tail[..j].rsplit(':').next().unwrap_or(""));
                rest = &tail[j + 1..];
            }
            None => {
                out.push_str(tail);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn hex(c: &str) -> Color {
    let h = c.trim_start_matches('#');
    u32::from_str_radix(h, 16).map(|v| 0xff00_0000 | (v & 0xff_ffff)).unwrap_or(rgba(239, 239, 241, 255))
}

/// A message's parts, each emote with its kind (bolli emote-kinds.ts): Kick's by the channel's emote sets (Kick's
/// own in the settings' "Twitch" slot), the rest words.
fn parts_of(segs: &[Segment], kinds: &ChannelEmotes) -> Vec<Part> {
    let mut out = Vec::new();
    for s in segs {
        match s {
            Segment::Text(t) | Segment::Link(t) | Segment::Highlight(t) => with_emoji(t, &mut out),
            Segment::Emote(e) => {
                let kind = match (&e.provider, &e.twitch_id) {
                    (EmoteProvider::Kick, Some(id)) => kinds.kind(id),
                    _ => EmoteKind::Word,
                };
                out.push(Part::Emote { url: e.url.clone(), name: e.name.clone(), kind });
            }
        }
    }
    out
}

/// Emoji as Twemoji pictures (ok_core::emoji); text around them kept unless only spaces.
fn with_emoji(t: &str, out: &mut Vec<Part>) {
    for p in crate::ui::emoji::split(t) {
        match p {
            crate::ui::emoji::Piece::Text(x) if !x.trim().is_empty() => out.push(Part::Text(x)),
            crate::ui::emoji::Piece::Text(_) => {}
            crate::ui::emoji::Piece::Emoji(u) => out.push(Part::Emoji(u)),
        }
    }
}

/// What a chat line that did not go means, in the person's language and without technical words.
fn friendly_send_error(e: &anyhow::Error) -> &'static str {
    use ok_core::auth::Fail;
    match Fail::of(e) {
        Some(Fail::Expired | Fail::NotSignedIn | Fail::NoApp | Fail::Refused) => tr("Your sign-in expired. Sign in again from Settings."),
        Some(Fail::NotAllowed) => tr("You can't write in this chat right now. It may be limited to followers or subscribers."),
        Some(Fail::TooFast) => tr("You are sending messages too fast. Wait a moment."),
        Some(Fail::SpecialChars) => tr("Your message has too many special characters."),
        Some(Fail::Offline) => tr("Couldn't reach Kick. Check the TV's internet connection."),
        Some(Fail::NoChannel) => tr("Couldn't find this channel."),
        _ => tr("Your message couldn't be sent. Try again."),
    }
}

impl ChatPanel {
    /// `account`: (the viewer's login, token) to post as them; Kick's chat is read only for now (sign-in pending).
    pub fn start(login: &str, account: Option<(String, String)>, notices: bool, data_dir: &std::path::Path) -> ChatPanel {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (out, out_rx) = channel::<(String, Option<String>)>();
        let (st, slug) = (stop.clone(), login.to_string());
        let _ = notices;
        let _ = tx.send(Up::Line(Line::system(tr(WELCOME))));
        // Writing needs a signed-in account, this TV's Kick app (kick-app.json) and the saved tokens.
        let cfg = account.and_then(|_| ok_core::auth::AppConfig::load(data_dir).ok()).filter(|_| ok_core::auth::Tokens::load(data_dir).is_some());
        let _ = tx.send(Up::CanSend(cfg.is_some()));
        if let Some(cfg) = cfg {
            let (dir, say_tx, say_slug) = (data_dir.to_path_buf(), tx.clone(), login.to_string());
            let _ = std::thread::Builder::new().name("ok-chat-say".into()).spawn(move || {
                let agent = ok_core::http::agent(concat!("octane-kick/", env!("CARGO_PKG_VERSION")));
                let mut broadcaster: Option<u64> = None;
                // Ends when the panel is dropped (its sender goes away).
                while let Ok((text, reply)) = out_rx.recv() {
                    let result = (|| -> anyhow::Result<()> {
                        let id = match broadcaster {
                            Some(id) => id,
                            None => {
                                let ch = ok_core::kick::channel(&agent, &say_slug)?.ok_or(ok_core::auth::Fail::NoChannel)?;
                                broadcaster = Some(ch.user_id);
                                ch.user_id
                            }
                        };
                        ok_core::auth::say(&agent, &cfg, &dir, id, &text, reply.as_deref())
                    })();
                    match result {
                        Ok(()) => crate::log("chat: line sent"),
                        Err(e) => {
                            crate::log(&format!("chat: could not send: {e:#}"));
                            let _ = say_tx.send(Up::Line(Line::system(friendly_send_error(&e))));
                        }
                    }
                }
            });
        }
        if let Err(e) = std::thread::Builder::new()
            .name("ok-chat".into())
            .spawn(move || {
                let agent = ok_core::http::agent(concat!("octane-kick/", env!("CARGO_PKG_VERSION")));
                let Some((chatroom, channel_id, kinds)) = chat_of(&agent, &slug) else {
                    crate::log(&format!("chat: no chatroom for {slug}"));
                    return;
                };
                crate::log(&format!("chat: {slug}"));
                centrifugo::run(&agent, chatroom, channel_id, &st, &mut |e| {
                    let up = match e {
                        Event::Message(m) => Up::Line(line_of(m, &kinds)),
                        Event::Deleted(id) => Up::Delete(id),
                        Event::Banned(login) => Up::Clear(Some(login)),
                        Event::Cleared => Up::Clear(None),
                        Event::Mode(m) => {
                            crate::log(&format!("chat: {}", if m == Mode::Websocket { "websocket" } else { "polling" }));
                            return true;
                        }
                        Event::Note(n) => {
                            crate::log(&format!("chat: {n}"));
                            return true;
                        }
                    };
                    tx.send(up).is_ok()
                });
            })
        {
            crate::log(&format!("chat: spawn failed: {e}"));
        }
        ChatPanel::new(stop, rx, out, login)
    }

    /// A past broadcast's chat played along with it (bolli chat/replay.ts, ok_core::vodchat::ChatReplay): every
    /// TICK_MS what is due at the video's position goes to the panel, pages asked ahead (Kick's
    /// `messages?start_time=`, ok_core::centrifugo::replay_page), a seek starts over.
    pub fn start_replay(video_id: &str, login: &str) -> ChatPanel {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (out, _out_rx) = channel::<(String, Option<String>)>();
        let pos = Arc::new(AtomicU64::new(0));
        let playing = Arc::new(AtomicBool::new(false));
        let (st, ps, pl, vid, slug) = (stop.clone(), pos.clone(), playing.clone(), video_id.to_string(), login.to_string());
        let _ = tx.send(Up::Line(Line::system(tr(WELCOME))));
        if let Err(e) = std::thread::Builder::new()
            .name("ok-replay".into())
            .spawn(move || {
                use ok_core::vodchat::{self, ChatReplay};
                let agent = ok_core::http::agent(concat!("octane-kick/", env!("CARGO_PKG_VERSION")));
                let Some((_, channel_id, kinds)) = chat_of(&agent, &slug) else {
                    crate::log(&format!("replay: no chat for {slug}"));
                    return;
                };
                // When the broadcast started (its second 0) and how long it is (None while it is still recorded).
                let video = match ok_core::kick::videos(&agent, &slug) {
                    Ok(vs) => vs.into_iter().find(|v| v.uuid == vid),
                    Err(e) => {
                        crate::log(&format!("replay: videos: {e:#}"));
                        None
                    }
                };
                // Kick lists the channel's last 20 or so: an older one (from the history) has no chat here.
                let Some(video) = video else {
                    crate::log(&format!("replay: {vid} not among {slug}'s videos"));
                    return;
                };
                let start_ms = ok_core::favorites::parse_iso_ms(&video.started_at);
                if start_ms == 0 {
                    crate::log(&format!("replay: {vid} has no start time"));
                    return;
                }
                let length = (!video.is_live && video.duration_s > 0).then_some(video.duration_s);
                let t0 = std::time::Instant::now();
                let mut r = ChatReplay::new(video.is_live);
                r.open(video.is_live);
                // Behind (a busy chat read a few seconds a page): the next page at once.
                let mut behind = false;
                while !st.load(Relaxed) {
                    if !std::mem::take(&mut behind) {
                        std::thread::sleep(std::time::Duration::from_millis(vodchat::TICK_MS));
                    }
                    if !pl.load(Relaxed) {
                        r.pause();
                        continue;
                    }
                    let at = ps.load(Relaxed) as f64 / 1000.0;
                    let now = t0.elapsed().as_millis() as u64;
                    let step = r.tick(at, now);
                    if step.reset && tx.send(Up::Clear(None)).is_err() {
                        return;
                    }
                    let mut due = step.due;
                    if let Some(f) = step.fetch {
                        match centrifugo::replay_page(&agent, channel_id, start_ms, &f.from, length) {
                            Ok(page) => {
                                behind = page.next.is_some() && page.reach.is_some_and(|reach| (reach as f64) < at + vodchat::AHEAD_S);
                                due.extend(r.on_page(f.run, page, f.start_from, at));
                            }
                            Err(e) => {
                                crate::log(&format!("replay: {e:#}"));
                                r.on_error(f.run, now);
                            }
                        }
                    }
                    for c in due {
                        if tx.send(Up::Line(line_of(c.message, &kinds))).is_err() {
                            return;
                        }
                    }
                }
            })
        {
            crate::log(&format!("chat: spawn failed: {e}"));
        }
        let mut p = ChatPanel::new(stop, rx, out, video_id);
        p.can_send = Some(false);
        p.replay = Some((pos, playing));
        p
    }

    /// The video's position for a replayed chat.
    pub fn set_position(&self, seconds: f64, playing: bool) {
        if let Some((p, pl)) = &self.replay {
            p.store((seconds.max(0.0) * 1000.0) as u64, Relaxed);
            pl.store(playing, Relaxed);
        }
    }

    /// Posts a line as the viewer (when `can_send`).
    pub fn send(&self, text: &str) {
        self.send_reply(text, None);
    }

    /// Posts a line as the viewer, as an answer to the message with this id when there is one.
    pub fn send_reply(&self, text: &str, reply_to: Option<String>) {
        if !text.trim().is_empty() {
            let _ = self.out.send((text.to_string(), reply_to));
        }
    }

    /// A message somebody wrote (not a notice) that could be replied to.
    fn pickable(s: &Shown) -> bool {
        !s.line.system && !s.line.id.is_empty() && !s.rows.is_empty()
    }

    /// Starts choosing a message to reply to, on the newest one; false when there is none.
    pub fn begin_pick(&mut self) -> bool {
        let Some(last) = self.shown.iter().rev().find(|s| Self::pickable(s)) else { return false };
        self.sel = Some(last.line.seq);
        self.sel_limit = self.shown.back().map(|s| s.line.seq).unwrap_or(0);
        true
    }

    pub fn picking(&self) -> bool {
        self.sel.is_some()
    }

    pub fn end_pick(&mut self) {
        self.sel = None;
        self.rects.clear();
    }

    /// Moves the choice to the next older (or newer) message; the panel scrolls to keep it in view.
    pub fn pick_move(&mut self, older: bool) {
        let seqs: Vec<usize> = self.shown.iter().filter(|s| Self::pickable(s)).map(|s| s.line.seq).collect();
        let Some(cur) = self.sel else { return };
        let Some(i) = seqs.iter().position(|q| *q == cur) else {
            // (the one picked scrolled out of the 150 kept: start again from the newest)
            self.sel = seqs.last().copied();
            self.sel_limit = self.shown.back().map(|s| s.line.seq).unwrap_or(0);
            return;
        };
        let q = if older { seqs[i.saturating_sub(1)] } else { seqs[(i + 1).min(seqs.len() - 1)] };
        self.pick_seq(q);
    }

    /// Chooses the message with this order number (the pointer, or a move).
    pub fn pick_seq(&mut self, q: usize) {
        if !self.shown.iter().any(|s| s.line.seq == q && Self::pickable(s)) {
            return;
        }
        self.sel = Some(q);
        if q < self.first_seq || q > self.sel_limit {
            self.sel_limit = q;
        }
    }

    /// The message chosen: its id and the name of who wrote it.
    pub fn picked(&self) -> Option<(String, String)> {
        let q = self.sel?;
        let s = self.shown.iter().find(|s| s.line.seq == q)?;
        let name = s.line.name.trim().trim_end_matches(':').trim();
        let name = if name.is_empty() { s.line.login.as_str() } else { name };
        Some((s.line.id.clone(), name.to_string()))
    }

    /// Where each message was drawn last (order number, x, y, width, height), while choosing.
    pub fn pick_rects(&self) -> &[(usize, f32, f32, f32, f32)] {
        &self.rects
    }

    /// Takes what came in (a few hundred at most: the oldest are skipped as Twitch's app does when too many come).
    pub fn tick(&mut self) {
        while let Ok(up) = self.rx.try_recv() {
            match up {
                Up::Line(l) => self.push(l),
                Up::Avatars(m) => {
                    self.avatars.extend(m);
                    if self.avatars.len() > MAX_AVATARS {
                        let active: HashSet<&str> = self.shown.iter().map(|s| s.line.user.as_str()).collect();
                        self.avatars.retain(|k, _| active.contains(k.as_str()));
                    }
                }
                Up::CanSend(b) => self.can_send = Some(b),
                Up::Delete(id) => self.shown.retain(|s| s.line.id != id),
                Up::Clear(Some(login)) => self.shown.retain(|s| s.line.login != login || s.line.system),
                Up::Clear(None) => self.shown.retain(|s| s.line.system && s.line.id.is_empty()),
            }
        }
    }
}

impl Drop for ChatPanel {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// A channel's chatroom, its id and its emotes' kinds (asked on the chat's worker); None when there is no such
/// channel or no chatroom.
fn chat_of(agent: &ok_core::http::Agent, slug: &str) -> Option<(u64, u64, ChannelEmotes)> {
    let ch = match ok_core::kick::channel(agent, slug) {
        Ok(Some(c)) => c,
        Ok(None) => return None,
        Err(e) => {
            crate::log(&format!("chat: channel: {e:#}"));
            return None;
        }
    };
    let kinds = match ok_core::kick::emote_sets(agent, slug) {
        Ok(sets) => ChannelEmotes::of(&sets, ch.id),
        Err(e) => {
            crate::log(&format!("chat: emotes: {e:#}"));
            ChannelEmotes::default()
        }
    };
    Some((ch.chatroom_id?, ch.id, kinds))
}

/// How the chat looks as Settings › Live Chat sets it (bolli chat-choice.ts `chatLayout`, `chatClasses`,
/// emote-kinds.ts `emoteShow`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub layout: ChatLayout,
    pub over: bool,
    pub background: ChatBackground,
    pub times: bool,
    pub avatars: bool,
    pub fade_s: u16,
    /// How each kind of emote shows: Twitch's, the channel's, other channels', word emotes.
    pub shows: [EmoteDisplay; 4],
}

impl Look {
    pub fn of(p: &Prefs, own: Option<Rect>) -> Look {
        let all = |d: EmoteDisplay| [d; 4];
        let shows = match p.chat_emotes {
            ChatEmotesMode::Pictures => all(EmoteDisplay::Pictures),
            ChatEmotesMode::Text => all(EmoteDisplay::Text),
            ChatEmotesMode::Hidden => all(EmoteDisplay::Hidden),
            ChatEmotesMode::Kinds => [p.chat_emotes_twitch, p.chat_emotes_channel, p.chat_emotes_other, p.chat_emotes_word],
        };
        Look {
            layout: chatlayout::layout(p, own),
            over: p.chat_over,
            background: p.chat_background,
            times: p.chat_times,
            // (Kick's messages carry no picture: no avatar column, whatever an older prefs.json says)
            avatars: false,
            fade_s: p.chat_fade_secs,
            shows,
        }
    }

    /// Whether messages can be chosen in this look: the side chat and the chat over the video (not the strips).
    pub fn can_pick(&self) -> bool {
        matches!(self.layout.flow, Flow::Column | Flow::Rows)
    }

    fn strip(&self) -> bool {
        matches!(self.layout.flow, Flow::Ticker | Flow::Band | Flow::One)
    }
}

/// The sizes at the look's scale (Medium: the panel's 22 px text, 32 px rows, 30 px emotes).
#[derive(Clone, Copy)]
struct Metrics {
    px: i32,
    line_h: f32,
    emote_h: f32,
    pad: f32,
}

impl Metrics {
    fn of(scale: f32) -> Metrics {
        Metrics { px: (PX as f32 * scale).round() as i32, line_h: LINE_H * scale, emote_h: EMOTE_H * scale, pad: PAD * scale }
    }
}

/// What a laid-out look was made for: another one lays the messages out again.
#[derive(Clone, Copy, PartialEq)]
struct LayoutKey {
    width: i32,
    px: i32,
    one_line: bool,
    times: bool,
    avatars: bool,
    shows: [EmoteDisplay; 4],
}

/// A strip's ticker (bolli panel.ts Ticker): the messages run across from the right at a pace, faster while more is
/// still to come; the next is taken once less than half the strip's width is still to come.
#[derive(Default)]
struct Ticker {
    items: VecDeque<(usize, f32)>,
    /// Where the first item starts, from the strip's left; and the items' length with their gaps.
    x: f32,
    length: f32,
    pace: f32,
}

const TICKER_PACE: f32 = 165.0;
const TICKER_CATCH_UP: f32 = 0.05;
const TICKER_FASTEST: f32 = 360.0;
const TICKER_GAP: f32 = 72.0;
/// One at a time: each message shows at least this long (bolli ONE_MS).
const ONE_MS: u128 = 3000;
/// Old messages fade out over this long once they have shown the setting's seconds (themes/chat.css bt-chat-gone).
const FADE_S: f32 = 0.6;

fn fade(look: &Look, came: Instant) -> f32 {
    if look.fade_s == 0 {
        return 1.0;
    }
    let past = came.elapsed().as_secs_f32() - look.fade_s as f32;
    1.0 - (past / FADE_S).clamp(0.0, 1.0)
}

fn kind_at(k: EmoteKind) -> usize {
    match k {
        EmoteKind::Twitch => 0,
        EmoteKind::Channel => 1,
        EmoteKind::Other => 2,
        EmoteKind::Word => 3,
    }
}

/// A time as the TV's clock shows it, HH:MM (bolli core/time.ts localClock).
pub fn local_hm(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Tm {
            tm_sec: std::ffi::c_int,
            tm_min: std::ffi::c_int,
            tm_hour: std::ffi::c_int,
            _rest: [isize; 10],
        }
        extern "C" {
            fn localtime_r(t: *const isize, out: *mut Tm) -> *mut Tm;
        }
        unsafe {
            let t = secs as isize;
            let mut tm = std::mem::zeroed::<Tm>();
            if !localtime_r(&t, &mut tm).is_null() {
                return format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
            }
        }
    }
    format!("{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60)
}

/// The start of the TV's day (local midnight) of a time, ms (bolli history.ts dayOf).
pub fn local_midnight_ms(ms: u64) -> u64 {
    #[cfg(unix)]
    {
        let secs = (ms / 1000) as i64;
        #[repr(C)]
        struct Tm {
            tm_sec: std::ffi::c_int,
            tm_min: std::ffi::c_int,
            tm_hour: std::ffi::c_int,
            _rest: [isize; 10],
        }
        extern "C" {
            fn localtime_r(t: *const isize, out: *mut Tm) -> *mut Tm;
        }
        unsafe {
            let t = secs as isize;
            let mut tm = std::mem::zeroed::<Tm>();
            if !localtime_r(&t, &mut tm).is_null() {
                let into = tm.tm_hour as u64 * 3600 + tm.tm_min as u64 * 60 + tm.tm_sec as u64;
                return ms.saturating_sub(into * 1000 + ms % 1000);
            }
        }
    }
    ms - ms % 86_400_000
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// bolli's example senders for Settings › Live Chat (chat-settings.ts EXAMPLES): name, colour, line, picture colour.
const EXAMPLES: [(&str, &str, &str, &str); 5] = [
    ("Mia", "#ff7f50", "hello from the sofa!", "#9147ff"),
    ("nightowl_88", "#1e90ff", "that play was clean KEKW", "#00897b"),
    ("Jonas", "#9acd32", "first time catching this live", "#e65100"),
    ("aurora", "#daa520", "the picture is so sharp tonight", "#3949ab"),
    ("Sam", "#ff69b4", "GG everyone", "#c2185b"),
];

impl ChatPanel {
    /// Settings › Live Chat's example (bolli chat-settings.ts): no chat joined, lines made here, the senders' pictures
    /// drawn here (a coloured circle with the name's first letter).
    pub fn example() -> ChatPanel {
        let (_tx, rx) = channel();
        let (out, _) = channel::<(String, Option<String>)>();
        let mut p = ChatPanel::new(Arc::new(AtomicBool::new(false)), rx, out, "example");
        p.can_send = Some(false);
        for (i, e) in EXAMPLES.iter().enumerate() {
            p.avatars.insert(format!("example{i}"), e.3.to_string());
        }
        p
    }

    /// The next example line (bolli `exampleLine`: KEKW as Kick's own emote).
    pub fn push_example(&mut self, n: usize) {
        let i = n % EXAMPLES.len();
        let (name, color, text, _) = EXAMPLES[i];
        let mut parts = Vec::new();
        for (j, w) in text.split(' ').enumerate() {
            if j > 0 || !parts.is_empty() {
                parts.push(Part::Text(" ".into()));
            }
            if w == "KEKW" {
                parts.push(Part::Emote { url: ok_core::kick::emote_url(37226), name: w.into(), kind: EmoteKind::Twitch });
            } else {
                parts.push(Part::Text(w.into()));
            }
        }
        let line = Line { id: format!("example{n}"), login: name.to_lowercase(), user: format!("example{i}"), name: format!("{name}:"), color: hex(color), parts, ..Line::system("") };
        self.push(Line { system: false, ..line });
    }

    fn push(&mut self, mut l: Line) {
        self.seq += 1;
        l.seq = self.seq;
        self.shown.push_back(Shown { line: l, rows: Vec::new(), width: 0.0, guessed: true });
        if self.shown.len() > KEPT {
            self.shown.pop_front();
        }
    }

    /// A message as its rows at `max` wide (one row: a strip), with the look's time, picture and emotes.
    fn layout(line: &Line, t: &mut Text, img: &mut Images, look: &Look, m: Metrics, max: f32) -> (Vec<Vec<Item>>, f32, bool) {
        let mut rows: Vec<Vec<Item>> = vec![Vec::new()];
        let mut ctx_w = 0.0f32;
        if let (Some((who, said)), false) = (&line.reply, line.system) {
            // Like Kick's own chat: a muted line above the message saying whom it answers and what was said.
            let tp = (m.px as f32 * 0.85).round() as i32;
            let lead = trf("Replying to {0}", &[&format!("@{who}")]);
            let full = if said.is_empty() { lead } else { format!("{lead}: {said}") };
            let fitted = t.fit(&full, tp, Weight::Regular, max);
            ctx_w = t.measure(&fitted, tp, Weight::Regular);
            rows = vec![vec![Item::Text(fitted, 0.0, rgba(173, 173, 184, 255), Weight::Regular, tp)], Vec::new()];
        }
        let mut x = 0.0f32;
        let mut guessed = false;
        let muted = rgba(173, 173, 184, 255);
        let (body, bw) = if line.system { (muted, Weight::Regular) } else { (rgba(239, 239, 241, 255), Weight::Regular) };
        let px = m.px;
        let space = t.measure("a a", px, bw) - t.measure("aa", px, bw);
        let mut run = String::new();
        let mut run_x = 0.0f32;
        let mut run_c = body;
        let mut run_w = bw;
        fn flush(rows: &mut Vec<Vec<Item>>, run: &mut String, run_x: f32, c: Color, w: Weight, px: i32) {
            if !run.is_empty() {
                rows.last_mut().unwrap().push(Item::Text(std::mem::take(run), run_x, c, w, px));
            }
        }
        enum W {
            Word(String, Color, Weight),
            Pic(String, f32),
            Avatar(String),
            Time(String),
        }
        let mut words: Vec<W> = Vec::new();
        let mut said = false;
        if !line.system {
            if look.times {
                words.push(W::Time(local_hm(line.at)));
            }
            if look.avatars && !line.user.is_empty() {
                words.push(W::Avatar(line.user.clone()));
            }
        }
        for b in &line.badges {
            words.push(W::Pic(b.clone(), m.emote_h));
        }
        if !line.name.is_empty() {
            words.push(W::Word(line.name.clone(), line.color, Weight::Bold));
        }
        let split = |s: &str, words: &mut Vec<W>, t: &mut Text| {
            for w in s.split_whitespace() {
                // A word wider than the panel (no spaces: Japanese, spam) is cut where it fits.
                let mut rest: Vec<char> = w.chars().collect();
                while !rest.is_empty() {
                    let mut n = rest.len();
                    while n > 1 && t.measure(&rest[..n].iter().collect::<String>(), px, bw) > max {
                        n = n * 3 / 4;
                    }
                    while n < rest.len() && t.measure(&rest[..n + 1].iter().collect::<String>(), px, bw) <= max {
                        n += 1;
                    }
                    words.push(W::Word(rest[..n].iter().collect(), body, bw));
                    rest.drain(..n);
                }
            }
        };
        for p in &line.parts {
            match p {
                Part::Text(s) => {
                    if !s.trim().is_empty() {
                        said = true;
                    }
                    split(s, &mut words, t);
                }
                Part::Emoji(u) => {
                    said = true;
                    words.push(W::Pic(u.clone(), m.emote_h));
                }
                Part::Emote { url, name, kind } => match look.shows[kind_at(*kind)] {
                    EmoteDisplay::Pictures => {
                        said = true;
                        words.push(W::Pic(url.clone(), m.emote_h));
                    }
                    EmoteDisplay::Text => {
                        said = true;
                        split(name, &mut words, t);
                    }
                    EmoteDisplay::Hidden => {}
                },
            }
        }
        let mut widest = ctx_w;
        for w in words {
            let (item_w, item) = match w {
                W::Pic(u, h) => {
                    let ew = match img.size(&u) {
                        Some((tw, th)) if th > 0.0 => (h * tw / th).min(h * 4.0),
                        _ => {
                            if !img.failed(&u) {
                                guessed = true;
                            }
                            h
                        }
                    };
                    (ew, Some(Item::Pic(u, 0.0, ew, h)))
                }
                W::Avatar(user) => {
                    let s = (px as f32 * 1.41).round();
                    (s, Some(Item::Avatar(user, 0.0, s)))
                }
                W::Time(s) => {
                    let tp = (px as f32 * 0.85).round() as i32;
                    let c = if look.over && look.background == ChatBackground::None { rgba(222, 222, 227, 255) } else { muted };
                    (t.measure(&s, tp, Weight::Regular), Some(Item::Text(s, 0.0, c, Weight::Regular, tp)))
                }
                W::Word(s, c, wt) => {
                    let ww = t.measure(&s, px, wt);
                    if c != run_c || wt != run_w {
                        flush(&mut rows, &mut run, run_x, run_c, run_w, px);
                    }
                    if x > 0.0 && x + ww > max {
                        flush(&mut rows, &mut run, run_x, run_c, run_w, px);
                        rows.push(Vec::new());
                        x = 0.0;
                    }
                    if run.is_empty() {
                        run_x = x;
                        run_c = c;
                        run_w = wt;
                    } else {
                        run.push(' ');
                    }
                    run.push_str(&s);
                    x += ww;
                    widest = widest.max(x);
                    x += space;
                    continue;
                }
            };
            flush(&mut rows, &mut run, run_x, run_c, run_w, px);
            if x > 0.0 && x + item_w > max {
                rows.push(Vec::new());
                x = 0.0;
            }
            if let Some(mut it) = item {
                match &mut it {
                    Item::Pic(_, ix, ..) | Item::Avatar(_, ix, _) | Item::Text(_, ix, ..) => *ix = x,
                }
                rows.last_mut().unwrap().push(it);
            }
            x += item_w;
            widest = widest.max(x);
            x += space;
        }
        flush(&mut rows, &mut run, run_x, run_c, run_w, px);
        // A chat message with nothing left (its emotes hidden) is not drawn (bolli panel.ts).
        if !line.system && !said {
            rows.clear();
        }
        (rows, widest, guessed)
    }

    fn draw_row(g: &mut Gfx, t: &mut Text, img: &mut Images, row: &[Item], x0: f32, y: f32, m: Metrics, a: f32, shadow: bool, avatars: &HashMap<String, String>) {
        for it in row {
            match it {
                Item::Text(s, x, c, w, px) => {
                    let ty = y + (m.line_h - *px as f32 * 1.25) / 2.0 + 1.0;
                    if shadow {
                        t.draw(g, s, x0 + x + 1.0, ty + 2.0, *px, *w, alpha(rgba(0, 0, 0, 255), 0.85 * a));
                    }
                    t.draw(g, s, x0 + x, ty, *px, *w, alpha(*c, a));
                }
                Item::Pic(u, x, w, h) => {
                    img.draw(g, u, x0 + x, y + (m.line_h - h) / 2.0, *w, *h, alpha(0xffff_ffff, a));
                }
                Item::Avatar(user, x, s) => {
                    let (ax, ay) = (x0 + x, y + (m.line_h - s) / 2.0);
                    match avatars.get(user).map(String::as_str) {
                        // The example's senders: a coloured circle with the first letter (bolli drawnAvatar).
                        Some(c) if c.starts_with('#') => {
                            g.rrect(ax, ay, *s, *s, s / 2.0, alpha(hex(c), a));
                        }
                        Some(u) if !u.is_empty() => match img.get(u) {
                            Some(tex) => g.image(tex, ax, ay, *s, *s, s / 2.0, alpha(0xffff_ffff, a)),
                            None => g.rrect(ax, ay, *s, *s, s / 2.0, alpha(rgba(255, 255, 255, 30), a)),
                        },
                        _ => g.rrect(ax, ay, *s, *s, s / 2.0, alpha(rgba(255, 255, 255, 30), a)),
                    }
                }
            }
        }
    }

    /// Draws the chat where the look places it (bolli panel.ts: column, rows, band, ticker, one).
    pub fn draw(&mut self, g: &mut Gfx, t: &mut Text, img: &mut Images, look: &Look) {
        self.want_avatars.store(look.avatars, Relaxed);
        let dt = self.last_draw.elapsed().as_secs_f32().min(0.1);
        self.last_draw = Instant::now();
        let l = look.layout;
        let p = l.place;
        let m = Metrics::of(l.scale);
        let strip = look.strip();
        let max = if strip { f32::INFINITY } else { p.w - 2.0 * m.pad };
        let key = LayoutKey { width: max.min(1e6) as i32, px: m.px, one_line: strip, times: look.times, avatars: look.avatars, shows: look.shows };
        if self.key != Some(key) {
            self.key = Some(key);
            for s in self.shown.iter_mut() {
                s.rows.clear();
                s.guessed = true;
            }
            self.ticker = Ticker::default();
        }
        for s in self.shown.iter_mut() {
            if s.guessed {
                let (rows, width, guessed) = Self::layout(&s.line, t, img, look, m, max);
                s.rows = rows;
                s.width = width;
                s.guessed = guessed;
            }
        }
        let shadow = look.over && look.background == ChatBackground::None;
        let bubbles = look.over && look.background == ChatBackground::Bubbles;
        // Its background: Twitch's panel beside the video, over it one see-through panel (bolli chat.css).
        if !look.over {
            g.rect(p.x, p.y, p.w, p.h, rgba(24, 24, 27, 255));
        } else if look.background == ChatBackground::Panel {
            g.rrect(p.x, p.y, p.w, p.h, 14.0 * l.scale, rgba(14, 14, 16, 153));
        }
        match l.flow {
            Flow::Column | Flow::Rows => {
                let column = l.flow == Flow::Column;
                let (top, bottom) = if column {
                    let edge = if p.x > 0.0 { p.x } else { p.x + p.w - 1.0 };
                    g.rect(edge, p.y, 1.0, p.h, rgba(255, 255, 255, 26));
                    t.draw(g, tr("STREAM CHAT"), p.x + PAD, p.y + 24.0, 20, Weight::Bold, rgba(173, 173, 184, 255));
                    (p.y + 70.0, p.y + p.h - 24.0)
                } else {
                    (p.y + m.pad * 0.6, p.y + p.h - m.pad * 0.6)
                };
                let gap = 8.0 * l.scale;
                let bpad = if bubbles { 6.0 * l.scale } else { 0.0 };
                // What may show, newest first, until the panel is full; over the video only whole messages show.
                // While choosing a message to reply to, the lines that came later wait out of sight.
                let end = match self.sel {
                    Some(_) => self.shown.iter().position(|s| s.line.seq > self.sel_limit).unwrap_or(self.shown.len()),
                    None => self.shown.len(),
                };
                self.rects.clear();
                let mut need = 0.0;
                let mut first = end;
                for i in (0..end).rev() {
                    let s = &self.shown[i];
                    if s.rows.is_empty() {
                        first = i;
                        continue;
                    }
                    let h = s.rows.len() as f32 * m.line_h + gap + 2.0 * bpad;
                    if !column && need + h > bottom - top {
                        break;
                    }
                    need += h;
                    first = i;
                    if need > bottom - top {
                        break;
                    }
                }
                // Twitch's column: the rows from the top until they fill it; over the video: to its bottom.
                let mut y = if column && need <= bottom - top { top } else { bottom - need };
                g.clip_push(p.x, top, p.w, bottom - top);
                self.first_seq = self.shown.get(first).map(|s| s.line.seq).unwrap_or(0);
                for s in self.shown.iter().skip(first).take(end - first) {
                    if s.rows.is_empty() {
                        continue;
                    }
                    // (choosing: every line stays fully visible)
                    let a = if self.sel.is_some() { 1.0 } else { fade(look, s.line.came) };
                    let h = s.rows.len() as f32 * m.line_h;
                    if self.sel.is_some() && Self::pickable(s) {
                        self.rects.push((s.line.seq, p.x, y - 3.0, p.w, h + 2.0 * bpad + 6.0));
                    }
                    if self.sel == Some(s.line.seq) {
                        g.rrect(p.x + 4.0, y - 3.0, p.w - 8.0, h + 2.0 * bpad + 6.0, 10.0 * l.scale, rgba(83, 252, 24, 44));
                        g.rect(p.x + 4.0, y - 3.0, 4.0, h + 2.0 * bpad + 6.0, rgba(83, 252, 24, 255));
                    }
                    if bubbles && a > 0.0 {
                        let c = if s.line.system { rgba(38, 38, 44, 217) } else { rgba(14, 14, 16, 191) };
                        g.rrect(p.x + m.pad - 2.0 * bpad, y, s.width + 4.0 * bpad, h + 2.0 * bpad, 10.0 * l.scale, alpha(c, a));
                    }
                    if a > 0.0 {
                        for (r, row) in s.rows.iter().enumerate() {
                            Self::draw_row(g, t, img, row, p.x + m.pad, y + bpad + r as f32 * m.line_h, m, a, shadow, &self.avatars);
                        }
                    }
                    y += h + gap + 2.0 * bpad;
                }
                g.clip_pop();
            }
            Flow::Band => {
                // A band of one-line rows, the newest at the bottom (bolli chat.css bt-chat--band: cut at its end).
                let n = ((p.h - m.pad * 0.4) / m.line_h).floor().max(1.0) as usize;
                let lines: Vec<&Shown> = self.shown.iter().filter(|s| !s.rows.is_empty()).collect();
                let from = lines.len().saturating_sub(n);
                let top = p.y + (p.h - n as f32 * m.line_h) / 2.0;
                g.clip_push(p.x + m.pad / 2.0, p.y, p.w - m.pad, p.h);
                let shown = lines.len() - from;
                for (k, s) in lines[from..].iter().enumerate() {
                    let a = fade(look, s.line.came);
                    let y = top + (n - shown + k) as f32 * m.line_h;
                    if bubbles && a > 0.0 {
                        g.rrect(p.x + m.pad - 6.0, y, s.width + 12.0, m.line_h, 10.0 * l.scale, alpha(rgba(14, 14, 16, 191), a));
                    }
                    if a > 0.0 {
                        Self::draw_row(g, t, img, &s.rows[0], p.x + m.pad, y, m, a, shadow, &self.avatars);
                    }
                }
                g.clip_pop();
            }
            Flow::One => {
                // The newest alone, each at least ONE_MS (meanwhile only the newest waits); it comes in from below.
                let newest = self.shown.iter().rev().find(|s| !s.rows.is_empty()).map(|s| s.line.seq);
                let due = self.one.is_none_or(|(_, at)| at.elapsed().as_millis() >= ONE_MS);
                if let Some(seq) = newest {
                    if due && self.one.is_none_or(|(s, _)| s != seq) {
                        self.one = Some((seq, Instant::now()));
                    }
                }
                if let Some((seq, at)) = self.one {
                    if let Some(s) = self.shown.iter().find(|s| s.line.seq == seq && !s.rows.is_empty()) {
                        let k = (at.elapsed().as_secs_f32() / 0.3).min(1.0);
                        let a = k * fade(look, at);
                        let y = p.y + (p.h - m.line_h) / 2.0 + (1.0 - k) * 18.0 * l.scale;
                        g.clip_push(p.x + m.pad / 2.0, p.y, p.w - m.pad, p.h);
                        if bubbles {
                            g.rrect(p.x + m.pad - 6.0, y, s.width.min(p.w - 2.0 * m.pad) + 12.0, m.line_h, 10.0 * l.scale, alpha(rgba(14, 14, 16, 191), a));
                        }
                        Self::draw_row(g, t, img, &s.rows[0], p.x + m.pad, y, m, a, shadow, &self.avatars);
                        g.clip_pop();
                    }
                }
            }
            Flow::Ticker => {
                let tk = &mut self.ticker;
                tk.x -= tk.pace.max(TICKER_PACE) * dt;
                while let Some(&(_, w)) = tk.items.front() {
                    if tk.x + w >= 0.0 {
                        break;
                    }
                    tk.items.pop_front();
                    tk.x += w;
                    tk.length -= w;
                }
                if tk.items.is_empty() {
                    tk.x = p.w;
                    tk.length = 0.0;
                }
                // The next once less than half its width is still to come: the newest not taken yet.
                if tk.x + tk.length <= 1.5 * p.w {
                    let last = tk.items.back().map(|i| i.0).unwrap_or(0);
                    let next = self.shown.iter().rev().find(|s| !s.rows.is_empty() && s.line.seq > last.max(self.ticked));
                    if let Some(s) = next {
                        let gap = (p.w - (tk.x + tk.length)).max(0.0);
                        let w = gap + s.width + TICKER_GAP * l.scale;
                        self.ticked = s.line.seq;
                        tk.items.push_back((s.line.seq, w));
                        tk.length += w;
                        tk.pace = (TICKER_PACE + (tk.x + tk.length - p.w).max(0.0) * TICKER_CATCH_UP).min(TICKER_FASTEST);
                    }
                }
                let y = p.y + (p.h - m.line_h) / 2.0;
                g.clip_push(p.x, p.y, p.w, p.h);
                let mut x = p.x + self.ticker.x;
                let items: Vec<(usize, f32)> = self.ticker.items.iter().copied().collect();
                for (_k, (seq, w)) in items.iter().enumerate() {
                    if let Some(s) = self.shown.iter().find(|s| s.line.seq == *seq && !s.rows.is_empty()) {
                        let start = x + (w - s.width - TICKER_GAP * l.scale);
                        if bubbles {
                            g.rrect(start - 6.0, y, s.width + 12.0, m.line_h, 10.0 * l.scale, rgba(14, 14, 16, 191));
                        }
                        Self::draw_row(g, t, img, &s.rows[0], start, y, m, 1.0, shadow, &self.avatars);
                    }
                    x += w;
                }
                g.clip_pop();
            }
        }
    }
}

#[cfg(test)]
mod pick_tests {
    use super::*;

    /// A panel with `n` messages that were laid out (one row each), as the drawing leaves them.
    fn panel(n: usize) -> ChatPanel {
        let mut p = ChatPanel::example();
        for i in 0..n {
            p.push_example(i);
        }
        for s in p.shown.iter_mut() {
            s.rows = vec![Vec::new()];
        }
        p
    }

    #[test]
    fn choosing_starts_on_the_newest_and_moves_through_the_messages() {
        let mut p = panel(4);
        assert!(p.begin_pick());
        assert!(p.picking());
        assert_eq!(p.sel, Some(4));
        p.pick_move(true);
        assert_eq!(p.sel, Some(3));
        assert_eq!(p.sel_limit, 4, "still in view: the window stays");
        // the drawing showed only from the 3rd message on: going older scrolls so the choice is in view
        p.first_seq = 3;
        p.pick_move(true);
        assert_eq!(p.sel, Some(2));
        assert_eq!(p.sel_limit, 2);
        // going newer past the window's end brings it along
        p.pick_move(false);
        assert_eq!(p.sel, Some(3));
        assert_eq!(p.sel_limit, 3);
        // the ends stay put
        for _ in 0..10 {
            p.pick_move(false);
        }
        assert_eq!(p.sel, Some(4));
        for _ in 0..10 {
            p.pick_move(true);
        }
        assert_eq!(p.sel, Some(1));
        p.end_pick();
        assert!(!p.picking());
    }

    #[test]
    fn the_message_chosen_gives_its_id_and_a_clean_name() {
        let mut p = panel(3);
        assert!(p.begin_pick());
        p.pick_move(true);
        let (id, name) = p.picked().unwrap();
        assert_eq!(id, "example1");
        assert!(!name.is_empty() && !name.ends_with(':'));
        // the pointer picks a message by its order number; an unknown one changes nothing
        p.pick_seq(1);
        assert_eq!(p.sel, Some(1));
        p.pick_seq(999);
        assert_eq!(p.sel, Some(1));
    }

    #[test]
    fn notices_and_empty_chats_cannot_be_replied_to() {
        let mut p = panel(0);
        assert!(!p.begin_pick());
        p.push(Line::system("Welcome to the chat room!"));
        for s in p.shown.iter_mut() {
            s.rows = vec![Vec::new()];
        }
        assert!(!p.begin_pick(), "a notice is not a message to answer");
    }
}

#[cfg(test)]
mod reply_text_tests {
    use super::plain_reply_text;

    #[test]
    fn emote_codes_become_their_names() {
        assert_eq!(plain_reply_text("hi [emote:37226:KEKW] there"), "hi KEKW there");
        assert_eq!(plain_reply_text("[emote:1:a][emote:2:b]"), "ab");
        assert_eq!(plain_reply_text("  spaced   out  "), "spaced out");
        assert_eq!(plain_reply_text("broken [emote:5"), "broken [emote:5");
        assert_eq!(plain_reply_text(""), "");
    }
}
