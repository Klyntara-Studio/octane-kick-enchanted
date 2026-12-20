// Copied from octane-twitch crates/ot-app/src/catalog.rs @707dd4c
//! What the screens show and ask on a worker thread: Home, Following, Favorites, History, Browse, Search,
//! channel pages, categories, VOD/clip playback, and account actions (follow, not interested).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ok_core::i18n::{tr, trf, trn};
use ok_core::browse::LiveStream;
use ok_core::http::Agent;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Kind {
    #[default]
    Stream,
    Category,
    /// An offline channel (search results, Following).
    Channel,
    /// A past broadcast, highlight or upload (id = video id).
    Video,
    /// A clip (id = slug).
    Clip,
    /// A favorite's round card (bolli tiles.ts FAVORITE_CHANNEL: All Favorites, Recently Watched Channels; id = login).
    Fav,
}

#[derive(Clone, Debug, Default)]
pub struct Card {
    pub kind: Kind,
    /// Channel login (streams) or category name.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub viewers: u64,
    pub image: String,
    /// The channel; videos and clips: the length (s), the date (YYYY-MM-DD) and where Twitch says the viewer stopped.
    pub login: String,
    pub length: u64,
    pub date: String,
    pub position: Option<u64>,
    /// A favorite's card: live now (a red ring and LIVE).
    pub live: bool,
    /// An offline channel drawn greyed in a stream's place (bolli tiles.ts GHOST: Watch History's ended streams).
    pub ghost: bool,
    /// The Watch History entry it stands for on a row that offers Remove from History ("": none).
    pub forget: String,
    /// A past broadcast still being recorded: when it began (ms since the epoch; 0: not recording). Kick gives such
    /// a video no length and no views yet, so its card shows a red dot and the time since then instead.
    pub recording_since_ms: u64,
}

impl Card {
    /// The time a recording has run (s), or None for anything not being recorded.
    pub fn recorded_s(&self, now_ms: u64) -> Option<u64> {
        (self.recording_since_ms > 0).then(|| now_ms.saturating_sub(self.recording_since_ms) / 1000)
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub title: String,
    pub cards: Vec<Card>,
}

pub enum Msg {
    /// The newest release, or why it could not be had.
    Update(Result<ok_core::update::Release, String>),
    Home(Vec<Row>),
    Browse(Vec<Card>),
    Search(String, Vec<Row>),
    Suggest(String, Vec<ok_core::browse::Suggestion>),
    Category(String, Vec<Card>),
    Channel(ok_core::browse::ChannelInfo),
    /// A channel page's rows (bolli channel.ts: Twitch's shelves) and its latest video (Watch Latest Video).
    ChannelRows(String, Vec<Row>, Option<Card>),
    Following(u64, Vec<Row>),
    /// What to give the player for a video or clip: (card id, address, HLS or a file).
    Play(String, String, bool),
    /// A past broadcast's stretches Twitch muted for copyrighted audio ((start, end) s).
    Muted(String, Vec<(f64, f64)>),
    /// Whether a past broadcast still records, and then Kick's DVR master for it ("" when none).
    Recording(String, bool, String),
    /// The player's live line for a channel (login): None when the ask failed, Some(None) when it is offline.
    LiveInfo(String, Option<Option<ok_core::vod::LiveUpdate>>),
    /// The viewer follows (true) or no longer follows a channel.
    Followed(String, bool),
    /// A past broadcast's qualities from its master playlist (name, height, media playlist), best first.
    Variants(String, Vec<(String, u32, String)>),
    /// A follow (true) or unfollow Twitch did not take (bolli follow.ts).
    FollowFailed(bool),
    /// The channel of what plays: its id, login, name and picture (the player's avatar).
    PlayChannel(ok_core::favorites::Favorite),
    /// A clip's past broadcast and where in it the clip starts (Watch Full Video).
    ClipVideo(String, String, u64),
    /// Twitch did not take Not interested.
    NotInterestedFailed,
    /// Whether the account follows the channel that plays (None: Twitch did not say).
    IsFollowing(String, Option<bool>),
    /// A channel to add to the favorites (the channel menu's Add to Favorites); None: Twitch did not say who it is.
    AddFavorite(Option<ok_core::favorites::Favorite>),
    /// Twitch's answer about the favorites asked (None: it failed; the last answer stays).
    Favorites(Option<Vec<ok_core::favorites::FavoriteState>>),
    /// Older past broadcasts of the favorites asked for Latest Broadcasts: what was asked (channel, cursor), what came.
    Latest(Vec<(ok_core::favorites::Favorite, String)>, Vec<(String, Vec<ok_core::vod::Video>, Option<String>)>),
    /// Twitch's answer about Watch History's channels and recordings.
    History(Option<ok_core::history::HistoryAnswer>),
    /// What just played, for Watch History: its channel and, for a past broadcast, the video.
    Watched(ok_core::favorites::Favorite, Option<ok_core::vod::Video>),
    /// Twitch's content gate for what is about to play (its id); None when it could not be asked (it plays).
    Gate(String, Option<ok_core::gate::GateInfo>),
    /// A video or clip that cannot play, and why (bolli session.ts `classify`).
    Failed(String, ok_core::gate::Failure),
    Error(String),
    /// A screen's list could not be had (bolli pager.ts): refused (Twitch answered no) or not (no answer: the
    /// network, Twitch's servers), which is asked again later.
    ListFailed(ListKey, bool),
    /// Favorites past the first batch (bolli favorites-feed.ts: asked after it, a batch at a time).
    FavoritesMore(Vec<ok_core::favorites::FavoriteState>),
}

/// A screen's list, as asked of the worker (bolli pager.ts: one rule for every screen).
#[derive(Clone, Debug, PartialEq)]
pub enum ListKey {
    Home,
    Browse,
    Following(u64),
    Category(String),
    Channel(String),
    Search(String),
}

impl ListKey {
    fn of(a: &Ask) -> Option<ListKey> {
        Some(match a {
            Ask::Home => ListKey::Home,
            Ask::Browse => ListKey::Browse,
            Ask::Following(session) => ListKey::Following(*session),
            Ask::Category(n) => ListKey::Category(n.clone()),
            Ask::Channel(l) | Ask::ChannelRows(l) => ListKey::Channel(l.clone()),
            Ask::Search(t) => ListKey::Search(t.clone()),
            _ => return None,
        })
    }

    /// What asks it again.
    pub fn asks(&self) -> Vec<Ask> {
        match self {
            ListKey::Home => vec![Ask::Home],
            ListKey::Browse => vec![Ask::Browse],
            ListKey::Following(session) => vec![Ask::Following(*session)],
            ListKey::Category(n) => vec![Ask::Category(n.clone())],
            ListKey::Channel(l) => vec![Ask::Channel(l.clone()), Ask::ChannelRows(l.clone())],
            ListKey::Search(t) => vec![Ask::Search(t.clone())],
        }
    }
}

/// Test hooks (launch parameters `fail_lists`, `fail_refused`): the next lists asked fail, as no answer or as
/// Twitch refusing.
pub static FAIL_LISTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static FAIL_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn test_fail() -> Option<anyhow::Error> {
    use std::sync::atomic::Ordering::Relaxed;
    FAIL_LISTS.try_update(Relaxed, Relaxed, |n| n.checked_sub(1)).ok()?;
    Some(anyhow::anyhow!(if FAIL_REFUSED.load(Relaxed) { "HTTP 403: (test hook)" } else { "test hook: no answer" }))
}

/// Kick answered and said no (an HTTP 4xx, or not found), as opposed to no answer at all.
fn refused(e: &str) -> bool {
    e.contains("HTTP 4") || e.contains("Kick: not found") || e.contains("no such channel")
}

/// An answer asked ahead is kept this long for the ask it stands for (bolli rest.ts fetches ahead; its tokens and
/// lists are this fresh at most when OK comes).
const AHEAD_KEEP: Duration = Duration::from_secs(60);

/// The key an ask's answer asked ahead is kept under (None: never asked ahead).
fn ahead_key(a: &Ask) -> Option<String> {
    Some(match a {
        Ask::Channel(l) => format!("c:{l}"),
        Ask::ChannelRows(l) => format!("r:{l}"),
        Ask::PlayVideo(id) => format!("v:{id}"),
        Ask::PlayClip(s) => format!("k:{s}"),
        Ask::Category(n) => format!("g:{n}"),
        _ => return None,
    })
}

/// An answer to keep: nothing in it failed (a failure is asked again when OK comes).
fn keepable(msgs: &[Msg]) -> bool {
    !msgs.iter().any(|m| matches!(m, Msg::ListFailed(..) | Msg::Error(_) | Msg::Failed(..)))
}

pub enum Ask {
    /// What an ask would answer, fetched ahead while focus rests on a tile (bolli rest.ts): kept for that ask. The
    /// number: only the newest of these is fetched (an older one still waiting is dropped).
    Ahead(u64, Box<Ask>),
    Home,
    Browse,
    Search(String),
    Suggest(String),
    Category(String),
    Channel(String),
    ChannelRows(String),
    Following(u64),
    /// The playback address of a video (id) or a clip (slug).
    PlayVideo(String),
    PlayClip(String),
    /// Twitch's content gate before a playback (bolli player.ts: decided before anything of it plays).
    /// What is about to play (a channel's slug, a video's uuid, a clip's id) and its channel's slug.
    Gate(ok_core::gate::Kind, String, String),
    /// The player's live line, with the broadcast's recording live rewind plays (bolli liveInfo).
    LiveInfo(String),
    Follow(String, bool),
    /// The channel of what plays (the player's avatar) and, signed in, whether the account follows it.
    IsFollowing(String),
    /// Not interested in this channel (its id): Twitch stops recommending it.
    NotInterested(String),
    /// Who this login is, to add it to the favorites.
    AddFavorite(String),
    /// The live states and past broadcasts of these favorites (bolli favorites-feed.ts: the first batch).
    Favorites(Vec<ok_core::favorites::Favorite>),
    /// The next page of these favorites' past broadcasts (channel, cursor) (bolli favorites-latest.ts).
    Latest(Vec<(ok_core::favorites::Favorite, String)>),
    /// The live states and recordings Watch History's tiles need (bolli api/history.ts).
    History(Vec<ok_core::history::Watched>),
    /// What plays, to note in Watch History: the channel (login) and the past broadcast (id), if one.
    Note(String, Option<String>),
    /// The account changed (signed in / out): later asks use it.
    SetToken(Option<String>),
    /// The newest release's manifest (its address), for Settings › Updates.
    Update(String),
}

pub fn stream_card(s: &LiveStream) -> Card {
    Card {
        kind: Kind::Stream,
        id: s.login.clone(),
        title: s.title.clone(),
        subtitle: s.game.clone(),
        viewers: s.viewers,
        image: s.image.clone(),
        login: s.login.clone(),
        ..Default::default()
    }
}

pub fn video_card(v: &ok_core::vod::Video) -> Card {
    Card {
        kind: Kind::Video,
        id: v.id.clone(),
        title: v.title.clone(),
        subtitle: v.game.clone(),
        viewers: v.views,
        image: ok_core::vod::sized(&v.preview, 440, 248),
        login: v.channel_login.clone(),
        length: v.length_seconds,
        date: v.published_at.get(..10).unwrap_or_default().to_string(),
        position: v.position,
        // (an unreadable start counts from now rather than from 1970)
        recording_since_ms: match (v.recording, ok_core::favorites::parse_iso_ms(&v.published_at)) {
            (false, _) => 0,
            (true, 0) => crate::chat::now_ms(),
            (true, t) => t,
        },
        ..Default::default()
    }
}

/// A Favorites or Watch History tile as a card (bolli tiles.ts: a stream, a past broadcast, a favorite's round card
/// or a ghost: an offline channel in a stream's place).
pub fn feed_card(item: &ok_core::favorites::FeedItem, now_ms: u64) -> Card {
    use ok_core::favorites::{ago, FeedItem};
    match item {
        FeedItem::Stream(s) => stream_card(&s.to_live_stream()),
        FeedItem::Video(v) => video_card(v),
        FeedItem::Channel(c) => {
            let game = c.last_game.as_ref().map(|g| if g.display_name.is_empty() { g.name.clone() } else { g.display_name.clone() }).unwrap_or_default();
            let when = c.last_live.as_deref().map(|l| ago(l, now_ms).to_lowercase()).filter(|a| !a.is_empty());
            if c.ghost {
                Card {
                    kind: Kind::Channel,
                    id: c.channel.login.clone(),
                    login: c.channel.login.clone(),
                    title: c.channel.display_name.clone(),
                    subtitle: when.map(|a| trf("Last live {0}", &[&a])).unwrap_or_else(|| tr("Offline").into()),
                    image: c.channel.avatar.clone(),
                    ghost: true,
                    ..Default::default()
                }
            } else {
                Card {
                    kind: Kind::Fav,
                    id: c.channel.login.clone(),
                    login: c.channel.login.clone(),
                    title: c.channel.display_name.clone(),
                    subtitle: match when {
                        Some(a) if !c.live => trf("Live {0}", &[&a]),
                        _ => game,
                    },
                    image: c.channel.avatar.clone(),
                    live: c.live,
                    ..Default::default()
                }
            }
        }
    }
}

/// A Favorites or Watch History row as cards.
pub fn feed_row(shelf: &ok_core::favorites::FeedShelf, now_ms: u64) -> Row {
    let card = |i: &ok_core::favorites::FeedItem| {
        let mut c = feed_card(i, now_ms);
        c.forget = ok_core::history::forget_key(shelf, i).unwrap_or_default();
        c
    };
    Row { title: shelf.title.clone(), cards: shelf.items.iter().map(card).collect() }
}

pub fn clip_card(c: &ok_core::vod::Clip) -> Card {
    Card {
        kind: Kind::Clip,
        id: c.slug.clone(),
        title: c.title.clone(),
        subtitle: c.game.clone(),
        viewers: c.views,
        image: ok_core::vod::sized(&c.thumbnail, 440, 248),
        login: c.channel_login.clone(),
        length: c.duration_seconds,
        date: c.created_at.get(..10).unwrap_or_default().to_string(),
        position: None,
        ..Default::default()
    }
}

/// 3:40:15 / 7:05 (bolli time.ts clock).
pub fn clock(s: u64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// 1,234 (bolli format.ts).
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn viewers(n: u64) -> String {
    // As Twitch's TV app writes them: 1,234 viewers (bolli format.ts).
    let c = count(n);
    trn("{0} viewer", "{0} viewers", n, &[&c])
}

pub fn views(n: u64) -> String {
    let c = count(n);
    trn("{0} view", "{0} views", n, &[&c])
}

pub struct Catalog {
    tx: Sender<Ask>,
    pub rx: Receiver<Msg>,
    ahead: Arc<AtomicU64>,
}

impl Catalog {
    pub fn start(token: Option<String>) -> Catalog {
        let (tx, ask_rx) = channel::<Ask>();
        let (main_tx, rx) = channel::<Msg>();
        let ahead = Arc::new(AtomicU64::new(0));
        let newest = ahead.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("ot-catalog".into())
            .spawn(move || {
                let agent = ok_core::http::agent(concat!("octane-kick/", env!("CARGO_PKG_VERSION")));
                // Signed in (Kick's sign-in is not written yet: always None for now).
                let mut auth = token;
                let mut kept: std::collections::HashMap<String, (Instant, Vec<Msg>)> = Default::default();
                let releases = agent.clone();
                let (favs_busy, hist_busy) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
                for ask in ask_rx {
                    // Asked ahead: answered into a list kept for the ask itself. The ask: answered from that list.
                    let (ask, sink) = match ask {
                        Ask::Ahead(n, inner) => {
                            let Some(key) = ahead_key(&inner) else { continue };
                            if n < newest.load(Ordering::Relaxed) || kept.get(&key).is_some_and(|k| k.0.elapsed() < AHEAD_KEEP) {
                                continue;
                            }
                            let (t, r) = channel::<Msg>();
                            (*inner, Some((key, t, r)))
                        }
                        a => {
                            if let Some((at, msgs)) = ahead_key(&a).and_then(|k| kept.remove(&k)) {
                                if at.elapsed() < AHEAD_KEEP {
                                    crate::log(&format!("catalog: {} answered from ahead", ahead_key(&a).unwrap_or_default()));
                                    for m in msgs {
                                        let _ = main_tx.send(m);
                                    }
                                    continue;
                                }
                            }
                            (a, None)
                        }
                    };
                    let msg_tx = match &sink {
                        Some((_, t, _)) => t.clone(),
                        None => main_tx.clone(),
                    };
                    let list = ListKey::of(&ask);
                    let r = match ask {
                        Ask::SetToken(t) => {
                            auth = t;
                            kept.clear();
                            continue;
                        }
                        // (on a thread of its own: GitHub's answer must not hold Twitch's asks back)
                        Ask::Update(url) => {
                            let (agent, tx) = (releases.clone(), msg_tx.clone());
                            let _ = std::thread::Builder::new().name("ot-update".into()).spawn(move || {
                                let r = ok_core::update::fetch_latest(&agent, &url, "io.github.klyntara.octane.kick.enchanted", cfg!(feature = "test-hooks"));
                                let _ = tx.send(Msg::Update(r.map_err(|e| format!("{e:#}"))));
                            });
                            continue;
                        }
                        // (an ask ahead inside one: never sent)
                        Ask::Ahead(..) => continue,
                        Ask::Channel(login) => ok_core::browse::channel(&agent, &login).map(Msg::Channel),
                        Ask::ChannelRows(login) => channel_rows(&agent, &login),
                        Ask::Following(session) => following().map(|rows| Msg::Following(session, rows)),
                        Ask::LiveInfo(login) => Ok(Msg::LiveInfo(login.clone(), ok_core::vod::live_info(&agent, &login).ok())),
                        // A failure says why, never the URL: it is signed.
                        Ask::PlayVideo(id) => match ok_core::vodplay::vod_master(&agent, &id) {
                            Ok(m) => {
                                // Its qualities first: the player starts at the one chosen.
                                let vs = ok_core::hls::parse_master(&m.text, &m.url).into_iter().filter(|v| v.height > 0).map(|v| (v.name, v.height, v.uri)).collect();
                                let _ = msg_tx.send(Msg::Variants(id.clone(), vs));
                                // Kick says whether it still records (its list still grows).
                                let _ = msg_tx.send(Msg::Recording(id.clone(), m.recording, m.dvr));
                                let _ = msg_tx.send(Msg::Play(id.clone(), m.url, true));
                                // (Kick mutes nothing it marks in the playlist)
                                Ok(Msg::Muted(id, Vec::new()))
                            }
                            Err((e, f)) => {
                                crate::log(&format!("catalog: video {id}: {f:?}: {e:#}"));
                                Ok(Msg::Failed(id, f))
                            }
                        },
                        // A clip: its HLS master on clips.kick.com, and its past broadcast (Watch Full Video).
                        Ask::PlayClip(slug) => match ok_core::kick::clip(&agent, &slug) {
                            Ok(Some(c)) => {
                                if let Some(v) = c.vod_uuid.clone() {
                                    let _ = msg_tx.send(Msg::ClipVideo(slug.clone(), v, c.vod_starts_at));
                                }
                                Ok(Msg::Play(slug, c.clip_url, true))
                            }
                            // (gone)
                            Ok(None) => Ok(Msg::Failed(slug, ok_core::gate::Failure::Offline)),
                            Err(e) => {
                                crate::log(&format!("catalog: clip {slug}: {e:#}"));
                                let f = ok_core::gate::classify_error(&e, false);
                                Ok(Msg::Failed(slug, f))
                            }
                        },
                        // Kick's `is_mature`; not known (the network): no answer, so it plays.
                        Ask::Gate(kind, id, login) => match ok_core::gate::gate_info(&agent, kind, &id, &login) {
                            Ok(g) => Ok(Msg::Gate(id, Some(g))),
                            Err(e) => {
                                crate::log(&format!("catalog: gate {id}: {e:#}"));
                                Ok(Msg::Gate(id, None))
                            }
                        },
                        Ask::Follow(login, on) => {
                            // Kick follow/unfollow is not written yet.
                            let r: anyhow::Result<bool> = Ok(false);
                            match r {
                                Ok(true) => Ok(Msg::Followed(login, on)),
                                Ok(false) => Ok(Msg::FollowFailed(on)),
                                Err(e) => {
                                    crate::log(&format!("catalog: follow {login} {on}: {e:#}"));
                                    Ok(Msg::FollowFailed(on))
                                }
                            }
                        }
                        // Favorites and Watch History ask Kick two things a channel (its page, its videos): on a thread of
                        // their own, so the screens' asks do not wait behind them; one of each at a time.
                        Ask::Favorites(list) => {
                            if favs_busy.swap(true, Ordering::AcqRel) {
                                crate::log("catalog: favorites still asking: skipped");
                                continue;
                            }
                            let (agent, tx, busy) = (agent.clone(), msg_tx.clone(), favs_busy.clone());
                            let spawned = std::thread::Builder::new().name("ok-favorites".into()).spawn(move || {
                                let t0 = Instant::now();
                                let first = &list[..list.len().min(ok_core::favorites::BATCH)];
                                let per = ok_core::favorites::videos_per_channel(list.len());
                                let r = ok_core::favorites::fetch_batch(&agent, first, per).map_err(|e| crate::log(&format!("catalog: favorites: {e:#}"))).ok();
                                let first_ok = r.is_some();
                                let _ = tx.send(Msg::Favorites(r));
                                // The rest in batches of BATCH, a pause between them (bolli favorites-feed.ts PAUSE_MS).
                                for chunk in list.chunks(ok_core::favorites::BATCH).skip(1).take_while(|_| first_ok) {
                                    std::thread::sleep(std::time::Duration::from_millis(ok_core::favorites::PAUSE_MS));
                                    match ok_core::favorites::fetch_batch(&agent, chunk, per) {
                                        Ok(v) => {
                                            let _ = tx.send(Msg::FavoritesMore(v));
                                        }
                                        Err(e) => {
                                            crate::log(&format!("catalog: favorites (more): {e:#}"));
                                            break;
                                        }
                                    }
                                }
                                crate::log(&format!("catalog: {} favorites in {} ms", list.len(), t0.elapsed().as_millis()));
                                busy.store(false, Ordering::Release);
                            });
                            if spawned.is_err() {
                                favs_busy.store(false, Ordering::Release);
                            }
                            continue;
                        }
                        Ask::Latest(due) => match ok_core::favorites::fetch_latest_pages(&agent, &due) {
                            Ok(pages) => Ok(Msg::Latest(due, pages)),
                            Err(e) => {
                                crate::log(&format!("catalog: latest: {e:#}"));
                                Ok(Msg::Latest(due, Vec::new()))
                            }
                        },
                        Ask::History(list) => {
                            if hist_busy.swap(true, Ordering::AcqRel) {
                                crate::log("catalog: history still asking: skipped");
                                continue;
                            }
                            let (agent, tx, busy) = (agent.clone(), msg_tx.clone(), hist_busy.clone());
                            let spawned = std::thread::Builder::new().name("ok-history".into()).spawn(move || {
                                let r = ok_core::history::fetch_history_answer(&agent, &list).map_err(|e| crate::log(&format!("catalog: history: {e:#}"))).ok();
                                let _ = tx.send(Msg::History(r));
                                busy.store(false, Ordering::Release);
                            });
                            if spawned.is_err() {
                                hist_busy.store(false, Ordering::Release);
                            }
                            continue;
                        }
                        Ask::Note(login, video) => {
                            let ch = ok_core::favorites::resolve_logins(&agent, std::slice::from_ref(&login)).ok().and_then(|v| v.into_iter().next());
                            let v = video.and_then(|id| ok_core::vod::video(&agent, &login, &id).map_err(|e| crate::log(&format!("catalog: note video {id}: {e:#}"))).ok());
                            match ch {
                                Some(c) => Ok(Msg::Watched(c, v)),
                                None => {
                                    crate::log(&format!("catalog: note: no channel {login}"));
                                    continue;
                                }
                            }
                        }
                        Ask::IsFollowing(login) => {
                            if let Some(c) = ok_core::favorites::resolve_logins(&agent, std::slice::from_ref(&login)).ok().and_then(|v| v.into_iter().next()) {
                                let _ = msg_tx.send(Msg::PlayChannel(c));
                            }
                            if auth.is_none() {
                                continue;
                            }
                            let r: Option<bool> = None; // Kick follow state is not written yet.
                            Ok(Msg::IsFollowing(login, r))
                        }
                        Ask::AddFavorite(login) => {
                            let c = ok_core::favorites::resolve_logins(&agent, std::slice::from_ref(&login))
                                .map_err(|e| crate::log(&format!("catalog: add favorite {login}: {e:#}")))
                                .ok()
                                .and_then(|v| v.into_iter().next());
                            Ok(Msg::AddFavorite(c))
                        }
                        Ask::NotInterested(id) => match anyhow::Result::<()>::Err(anyhow::anyhow!("not available on Kick yet")) {
                            Ok(()) => continue,
                            Err(e) => {
                                crate::log(&format!("catalog: not interested {id}: {e:#}"));
                                Ok(Msg::NotInterestedFailed)
                            }
                        },
                        Ask::Home => home(&agent).map(Msg::Home),
                        // Browse: Kick's 40 most watched categories, as one page.
                        Ask::Browse => ok_core::browse::top_categories(&agent, 40).map(|v| Msg::Browse(v.iter().map(category_card).collect())),
                        Ask::Search(term) => search(&agent, &term).map(|r| Msg::Search(term, r)),
                        Ask::Suggest(text) => ok_core::browse::suggest(&agent, &text).map(|v| Msg::Suggest(text, v)),
                        Ask::Category(name) => ok_core::browse::category_streams(&agent, &name, 24).map(|v| Msg::Category(name, v.iter().map(stream_card).collect())),
                    };
                    let r = match list.as_ref().filter(|_| sink.is_none()).and_then(|_| test_fail()) {
                        Some(e) => Err(e),
                        None => r,
                    };
                    let _ = msg_tx.send(r.unwrap_or_else(|e| {
                        let e = format!("{e:#}");
                        match list {
                            Some(l) => {
                                crate::log(&format!("catalog: {l:?} failed: {e}"));
                                Msg::ListFailed(l, refused(&e))
                            }
                            None => Msg::Error(e),
                        }
                    }));
                    if let Some((key, t, r)) = sink {
                        drop((t, msg_tx));
                        let msgs: Vec<Msg> = r.try_iter().collect();
                        if keepable(&msgs) {
                            crate::log(&format!("catalog: {key} asked ahead"));
                            kept.retain(|_, k| k.0.elapsed() < AHEAD_KEEP);
                            kept.insert(key, (Instant::now(), msgs));
                        }
                    }
                }
            }) {
            crate::log(&format!("catalog: spawn failed: {e}"));
        }
        Catalog { tx, rx, ahead }
    }

    pub fn ask(&self, a: Ask) {
        let _ = self.tx.send(a);
    }

    /// Fetches ahead what these asks answer (focus rests on a tile): only the newest call's asks are fetched.
    pub fn ahead(&self, asks: Vec<Ask>) {
        let n = self.ahead.fetch_add(1, Ordering::Relaxed) + 1;
        for a in asks {
            let _ = self.tx.send(Ask::Ahead(n, Box::new(a)));
        }
    }
}

pub fn category_card(c: &ok_core::browse::Category) -> Card {
    Card {
        kind: Kind::Category,
        id: c.name.clone(),
        title: c.display_name.clone(),
        subtitle: String::new(),
        viewers: c.viewers,
        image: c.box_art.clone(),
        ..Default::default()
    }
}

/// Search's result rows (bolli search.ts): Channels (live ones marked LIVE), then Games. Below three characters Kick
/// does not search: no rows.
fn search(agent: &Agent, term: &str) -> anyhow::Result<Vec<Row>> {
    let r = ok_core::browse::search(agent, term)?;
    let mut rows = Vec::new();
    let channels: Vec<Card> = r
        .channels
        .iter()
        .map(|c| Card {
            kind: Kind::Channel,
            id: c.login.clone(),
            login: c.login.clone(),
            title: c.name.clone(),
            subtitle: if c.live { tr("LIVE").into() } else { String::new() },
            image: c.avatar.clone(),
            live: c.live,
            ..Default::default()
        })
        .collect();
    if !channels.is_empty() {
        rows.push(Row { title: "Channels".into(), cards: channels });
    }
    if !r.categories.is_empty() {
        rows.push(Row { title: "Games".into(), cards: r.categories.iter().map(category_card).collect() });
    }
    Ok(rows)
}

/// Home: the most watched live channels in the app's language (Kick's live list ignores the language asked, so it
/// is picked from the first four pages, 128 channels), then the most watched of all, then categories.
fn home(agent: &Agent) -> anyhow::Result<Vec<Row>> {
    let mut rows = Vec::new();
    let top = ok_core::browse::top_streams(agent, 4 * ok_core::browse::LIVE_PAGE)?;
    let lang = ok_core::browse::kick_language(ok_core::i18n::get());
    let mine = ok_core::browse::in_language(&top, lang, 24);
    if !mine.is_empty() {
        rows.push(Row { title: "Popular in your language".into(), cards: mine.iter().map(stream_card).collect() });
    }
    rows.push(Row { title: "Live channels we think you'll like".into(), cards: top.iter().take(24).map(stream_card).collect() });
    let cats = ok_core::browse::top_categories(agent, 20)?;
    rows.push(Row {
        title: "Categories we think you'll like".into(),
        cards: cats.iter().map(category_card).collect(),
    });
    Ok(rows)
}

/// A channel page's rows: its past broadcasts, then its most viewed clips.
fn channel_rows(agent: &Agent, login: &str) -> anyhow::Result<Msg> {
    let v = ok_core::vod::channel_videos(agent, login, login)?;
    let rows = v
        .shelves
        .iter()
        .map(|s| Row {
            title: s.title.clone(),
            cards: s
                .items
                .iter()
                .map(|i| match i {
                    ok_core::vod::ShelfItem::Video(v) => video_card(v),
                    ok_core::vod::ShelfItem::Clip(c) => clip_card(c),
                })
                .collect(),
        })
        .filter(|r| !r.cards.is_empty())
        .collect();
    Ok(Msg::ChannelRows(login.to_string(), rows, v.latest.as_ref().map(video_card)))
}

/// Following (bolli account/following.ts): Kick's followed channels need a sign-in, which is not written yet.
fn following() -> anyhow::Result<Vec<Row>> {
    anyhow::bail!("Following is not available on Kick yet")
}
