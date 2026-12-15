//! Kick's web API: the data layer that replaces `twitch.rs` (channels, live lists, categories, search, VODs,
//! clips and emotes).
//!
//! These are the endpoints kick.com's own pages use. They answer JSON without a session or a client secret
//! (checked with curl and ureq + rustls on 2026-12-12, notes/PLAN.md «Endpoints web probados hoy»). Kick's
//! official API (`api.kick.com/public`) needs an app token even to read, so a TV app cannot use it.
//!
//! Every `*_of` / `parse_*` function is pure and tested against trimmed real answers in `tests/fixtures/kick_*.json`.
//! The fetch functions only build the address, ask, and hand the JSON to them. Signed addresses (the live
//! master's `token=`, the VOD master's `init=`) are never logged and never shown by `Debug`.
//!
//! Kick is loose with types: `followers_count` is a string on the channel page and a number in search,
//! `livestream_id` is a string in clips, and the profile picture is `profile_pic`, `profilepic`, `profilePic` or
//! `profile_picture` depending on the endpoint. [`num`], [`text`] and [`pic`] smooth this over.

use crate::http::{self, Agent};
use anyhow::{bail, Context};
use serde_json::{json, Value};
use std::io::Read;

/// The site and its API.
pub const SITE: &str = "https://kick.com";
/// `web.kick.com`: VOD playback and the realtime (chat) handshake.
pub const WEB: &str = "https://web.kick.com";
/// Search answers 400 «Please enter at least 3 characters» below this.
pub const SEARCH_MIN: usize = 3;

// ---------------------------------------------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------------------------------------------

/// One of Kick's six top categories (Games, IRL, Music, Gambling, Creative, Alternative).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentCategory {
    pub id: u64,
    pub name: String,
    pub slug: String,
    /// An emoji.
    pub icon: String,
}

/// A category as Kick lists it (Kick calls it a subcategory: «Just Chatting», «Fortnite»...).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Category {
    pub id: u64,
    pub name: String,
    pub slug: String,
    /// The parent category's slug (`irl`, `games`...), empty when the answer leaves it out.
    pub parent: String,
    pub viewers: u64,
    pub is_mature: bool,
    pub tags: Vec<String>,
    /// Box art, empty when the answer has none.
    pub banner: String,
}

/// A channel that is live, from a live list or from its channel page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Livestream {
    pub id: u64,
    pub channel_id: u64,
    /// The channel's slug: what the other endpoints and the player take.
    pub slug: String,
    /// The display name.
    pub username: String,
    pub profile_pic: String,
    pub title: String,
    pub viewers: u64,
    /// Kick's language name («English», «Spanish»).
    pub language: String,
    pub is_mature: bool,
    /// `2026-12-12 21:02:14` (UTC, as Kick writes it).
    pub started_at: String,
    /// Preview image; empty on the channel page (Kick sends `null` there).
    pub thumbnail: String,
    pub categories: Vec<Category>,
    pub tags: Vec<String>,
}

impl Livestream {
    /// The first category's name, which is what a card shows under the title.
    pub fn category_name(&self) -> &str {
        self.categories.first().map_or("", |c| c.name.as_str())
    }
}

/// A page of a live list, and the next page's number when there is one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LivePage {
    pub streams: Vec<Livestream>,
    pub next_page: Option<u32>,
}

/// A page of categories.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CategoryPage {
    pub categories: Vec<Category>,
    pub next_page: Option<u32>,
}

/// A channel page (`v2/channels/{slug}`). The live master is not kept here: see [`live_master_of`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Channel {
    pub id: u64,
    pub user_id: u64,
    pub slug: String,
    pub username: String,
    pub profile_pic: String,
    pub bio: String,
    pub followers: u64,
    pub verified: bool,
    pub vod_enabled: bool,
    pub banner: String,
    pub offline_banner: String,
    /// The chat room the realtime (Centrifugo) channel `chatrooms.<id>.v2` is named after.
    pub chatroom_id: Option<u64>,
    /// `Some` while the channel is live.
    pub livestream: Option<Livestream>,
    pub recent_categories: Vec<Category>,
}

/// A channel found by search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchChannel {
    pub id: u64,
    pub slug: String,
    pub username: String,
    pub profile_pic: String,
    pub followers: u64,
    pub is_live: bool,
    pub verified: bool,
}

/// What search found: channels and categories (Kick's `livestreams` part only ever had tags).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchResult {
    pub channels: Vec<SearchChannel>,
    pub categories: Vec<Category>,
}

/// A past broadcast (`v2/channels/{slug}/videos`). The first one is still being recorded while the channel is
/// live (`is_live`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Video {
    /// The broadcast's id.
    pub id: u64,
    /// The video's uuid: what [`vod_playback`] takes.
    pub uuid: String,
    pub title: String,
    pub started_at: String,
    pub duration_s: u64,
    pub views: u64,
    pub language: String,
    pub is_mature: bool,
    pub is_live: bool,
    pub thumbnail: String,
    pub categories: Vec<Category>,
}

/// The answer of `POST web.kick.com/api/v1/stream/{uuid}/playback`. Every address in it is signed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct VodPlayback {
    /// The VOD master (`web.kick.com/api/v1/stream/manifest.m3u8?init=<JWT, 1 h>`).
    pub vod: String,
    /// Kick's DVR playlist on `stream.kick.com` while the broadcast is still live; empty otherwise.
    pub dvr: String,
    /// `vod`, or `live` while the broadcast is still being recorded.
    pub status: String,
    pub duration_s: u64,
}

impl std::fmt::Debug for VodPlayback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VodPlayback")
            .field("vod", &http::strip_query(&self.vod))
            .field("dvr", &http::strip_query(&self.dvr))
            .field("status", &self.status)
            .field("duration_s", &self.duration_s)
            .finish()
    }
}

/// A clip. `clip_url` is an HLS master on `clips.kick.com`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Clip {
    pub id: String,
    pub title: String,
    pub clip_url: String,
    pub thumbnail: String,
    pub views: u64,
    pub duration_s: u64,
    pub created_at: String,
    pub is_mature: bool,
    pub category: String,
    pub category_slug: String,
    pub channel_slug: String,
    pub channel_name: String,
    pub channel_pic: String,
    /// Who clipped it.
    pub creator: String,
    /// The broadcast it came from and where in it (seconds), when Kick says (only `v2/clips/{id}` does).
    pub vod_uuid: Option<String>,
    pub vod_starts_at: u64,
}

/// A page of clips and the cursor for the next one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipPage {
    pub clips: Vec<Clip>,
    pub next_cursor: Option<String>,
}

/// How a clip list is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipSort {
    Views,
    Date,
}

/// Which clips a list covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipTime {
    Day,
    Week,
    Month,
    All,
}

/// An emote; `[emote:<id>:<name>]` in chat text. Its picture: [`emote_url`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emote {
    pub id: u64,
    pub name: String,
    pub subscribers_only: bool,
}

/// One set from `kick.com/emotes/{slug}`: the channel's own (id = the channel's id), `Global` or `Emoji`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmoteSet {
    pub id: String,
    pub name: String,
    pub emotes: Vec<Emote>,
}

/// An image's format, read from its first bytes (`files.kick.com` sends `binary/octet-stream` or a wrong type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Gif,
    Png,
    Webp,
    Jpeg,
}

// ---------------------------------------------------------------------------------------------------------------
// Parsing (pure)
// ---------------------------------------------------------------------------------------------------------------

/// A number Kick sent as a number or as a string («1975624»); 0 when it is neither.
pub fn num(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0)
}

/// A string, or "" for null or anything else.
pub fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// A user's picture, whatever the endpoint named it.
pub fn pic(user: &Value) -> String {
    ["profile_pic", "profilepic", "profilePic", "profile_picture"].iter().map(|k| text(&user[*k])).find(|s| !s.is_empty()).unwrap_or_default()
}

/// An image object (`{src, srcset}` or `{url, responsive}`), or a plain string.
fn image(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    ["src", "url"].iter().map(|k| text(&v[*k])).find(|s| !s.is_empty()).unwrap_or_default()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// The number in a Laravel paginator's `next_page_url` (`...?page=2`).
fn next_page(v: &Value) -> Option<u32> {
    let url = v["next_page_url"].as_str()?;
    url.split(['?', '&']).find_map(|p| p.strip_prefix("page=")).and_then(|n| n.parse().ok())
}

pub fn parent_category_of(v: &Value) -> ParentCategory {
    ParentCategory { id: num(&v["id"]), name: text(&v["name"]), slug: text(&v["slug"]), icon: text(&v["icon"]) }
}

pub fn category_of(v: &Value) -> Category {
    let parent = &v["category"];
    Category {
        id: num(&v["id"]),
        name: text(&v["name"]),
        slug: text(&v["slug"]),
        parent: parent["slug"].as_str().or(v["parent_category"].as_str()).unwrap_or_default().to_string(),
        viewers: num(&v["viewers"]),
        is_mature: v["is_mature"].as_bool().unwrap_or(false),
        tags: strings(&v["tags"]),
        banner: image(&v["banner"]),
    }
}

fn categories_of(v: &Value) -> Vec<Category> {
    v.as_array().map(|a| a.iter().map(category_of).collect()).unwrap_or_default()
}

/// A live broadcast. `channel` fills what the broadcast object leaves out (the channel page nests the broadcast
/// inside the channel; the live lists nest the channel inside the broadcast).
pub fn livestream_of(v: &Value, channel: &Value) -> Livestream {
    let ch = if v["channel"].is_object() { &v["channel"] } else { channel };
    Livestream {
        id: num(&v["id"]),
        channel_id: num(&v["channel_id"]),
        slug: text(&ch["slug"]),
        username: text(&ch["user"]["username"]),
        profile_pic: pic(&ch["user"]),
        title: text(&v["session_title"]),
        viewers: if v["viewer_count"].is_null() { num(&v["viewers"]) } else { num(&v["viewer_count"]) },
        language: text(&v["language"]),
        is_mature: v["is_mature"].as_bool().unwrap_or(false),
        started_at: text(&v["start_time"]),
        thumbnail: image(&v["thumbnail"]),
        categories: categories_of(&v["categories"]),
        tags: strings(&v["tags"]),
    }
}

/// `stream/livestreams/{lang}`.
pub fn parse_live_page(v: &Value) -> LivePage {
    let streams = v["data"].as_array().map(|a| a.iter().map(|s| livestream_of(s, &Value::Null)).collect()).unwrap_or_default();
    LivePage { streams, next_page: next_page(v) }
}

/// `api/v1/categories`.
pub fn parse_parent_categories(v: &Value) -> Vec<ParentCategory> {
    v.as_array().map(|a| a.iter().map(parent_category_of).collect()).unwrap_or_default()
}

/// `api/v1/subcategories`.
pub fn parse_category_page(v: &Value) -> CategoryPage {
    CategoryPage { categories: categories_of(&v["data"]), next_page: next_page(v) }
}

/// `api/v2/channels/{slug}`.
pub fn parse_channel(v: &Value) -> Channel {
    Channel {
        id: num(&v["id"]),
        user_id: num(&v["user_id"]),
        slug: text(&v["slug"]),
        username: text(&v["user"]["username"]),
        profile_pic: pic(&v["user"]),
        bio: text(&v["user"]["bio"]),
        followers: num(&v["followers_count"]),
        // `true` on the channel page, an object (when) in search.
        verified: v["verified"].as_bool().unwrap_or(v["verified"].is_object()),
        vod_enabled: v["vod_enabled"].as_bool().unwrap_or(false),
        banner: image(&v["banner_image"]),
        offline_banner: image(&v["offline_banner_image"]),
        chatroom_id: v["chatroom"]["id"].as_u64(),
        livestream: v["livestream"].is_object().then(|| livestream_of(&v["livestream"], v)),
        recent_categories: categories_of(&v["recent_categories"]),
    }
}

/// `api/search`.
pub fn parse_search(v: &Value) -> SearchResult {
    let channels = v["channels"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| SearchChannel {
                    id: num(&c["id"]),
                    slug: text(&c["slug"]),
                    username: text(&c["user"]["username"]),
                    profile_pic: pic(&c["user"]),
                    followers: if c["followersCount"].is_null() { num(&c["followers_count"]) } else { num(&c["followersCount"]) },
                    is_live: c["isLive"].as_bool().unwrap_or(false),
                    verified: c["verified"].is_object() || c["verified"].as_bool().unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default();
    SearchResult { channels, categories: categories_of(&v["categories"]) }
}

/// `api/v2/channels/{slug}/videos`. Kick gives the duration in milliseconds.
pub fn parse_videos(v: &Value) -> Vec<Video> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|x| Video {
                    id: num(&x["id"]),
                    uuid: text(&x["video"]["uuid"]),
                    title: text(&x["session_title"]),
                    started_at: text(&x["start_time"]),
                    duration_s: num(&x["duration"]) / 1000,
                    views: if x["views"].is_null() { num(&x["video"]["views"]) } else { num(&x["views"]) },
                    language: text(&x["language"]),
                    is_mature: x["is_mature"].as_bool().unwrap_or(false),
                    is_live: x["is_live"].as_bool().unwrap_or(false),
                    thumbnail: image(&x["thumbnail"]),
                    categories: categories_of(&x["categories"]),
                })
                .filter(|v| !v.uuid.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The answer of the VOD playback POST; `None` without a VOD master.
pub fn parse_vod_playback(v: &Value) -> Option<VodPlayback> {
    let vod = text(&v["playback_url"]["vod"]);
    if !vod.starts_with("https://") {
        return None;
    }
    Some(VodPlayback {
        vod,
        dvr: text(&v["playback_url"]["dvr"]),
        status: text(&v["video_session"]["video_stream_status"]),
        duration_s: num(&v["video_session"]["video_duration"]),
    })
}

pub fn clip_of(c: &Value) -> Clip {
    let vod = text(&c["vod"]["id"]);
    Clip {
        id: text(&c["id"]),
        title: text(&c["title"]),
        clip_url: text(&c["clip_url"]),
        thumbnail: text(&c["thumbnail_url"]),
        views: if c["view_count"].is_null() { num(&c["views"]) } else { num(&c["view_count"]) },
        duration_s: num(&c["duration"]),
        created_at: text(&c["created_at"]),
        is_mature: c["is_mature"].as_bool().unwrap_or(false),
        category: text(&c["category"]["name"]),
        category_slug: text(&c["category"]["slug"]),
        channel_slug: text(&c["channel"]["slug"]),
        channel_name: text(&c["channel"]["username"]),
        channel_pic: pic(&c["channel"]),
        creator: text(&c["creator"]["username"]),
        vod_uuid: (!vod.is_empty()).then_some(vod),
        vod_starts_at: num(&c["vod_starts_at"]),
    }
}

/// `api/v2/clips` and `api/v2/channels/{slug}/clips`.
pub fn parse_clip_page(v: &Value) -> ClipPage {
    let clips = v["clips"].as_array().map(|a| a.iter().map(clip_of).filter(|c| !c.clip_url.is_empty()).collect()).unwrap_or_default();
    ClipPage { clips, next_cursor: v["nextCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_string) }
}

/// `api/v2/clips/{id}`.
pub fn parse_clip(v: &Value) -> Option<Clip> {
    v["clip"].is_object().then(|| clip_of(&v["clip"])).filter(|c| !c.clip_url.is_empty())
}

/// `kick.com/emotes/{slug}`: the channel's set (named after the user), then `Global` and `Emoji`.
pub fn parse_emote_sets(v: &Value) -> Vec<EmoteSet> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|s| {
                    let channel = s["slug"].is_string();
                    EmoteSet {
                        id: if channel { num(&s["id"]).to_string() } else { text(&s["id"]) },
                        name: if channel { text(&s["user"]["username"]) } else { text(&s["name"]) },
                        emotes: s["emotes"]
                            .as_array()
                            .map(|e| e.iter().map(|e| Emote { id: num(&e["id"]), name: text(&e["name"]), subscribers_only: e["subscribers_only"].as_bool().unwrap_or(false) }).collect())
                            .unwrap_or_default(),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The channel's live master playlist, or `None` when it is offline. `playback_url` comes even when the channel
/// is offline (`livestream: null`), so the broadcast decides.
pub fn live_master_of(channel: &Value) -> Option<String> {
    if channel["livestream"].is_null() {
        return None;
    }
    channel["playback_url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string)
}

/// An emote's picture (70×70; animated emotes are GIFs). `files.kick.com/emotes/{id}/` without `fullsize` is 403.
pub fn emote_url(id: u64) -> String {
    format!("https://files.kick.com/emotes/{id}/fullsize")
}

/// What the bytes are, by their signature.
pub fn image_format(b: &[u8]) -> Option<ImageFormat> {
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else {
        None
    }
}

/// Search's own rule: at least [`SEARCH_MIN`] characters (not bytes) once trimmed.
pub fn searchable(term: &str) -> bool {
    term.trim().chars().count() >= SEARCH_MIN
}

fn clip_query(sort: ClipSort, time: ClipTime, cursor: Option<&str>) -> String {
    let sort = match sort {
        ClipSort::Views => "view",
        ClipSort::Date => "date",
    };
    let time = match time {
        ClipTime::Day => "day",
        ClipTime::Week => "week",
        ClipTime::Month => "month",
        ClipTime::All => "all",
    };
    let mut q = format!("sort={sort}&time={time}");
    if let Some(c) = cursor {
        q.push_str("&cursor=");
        q.push_str(&enc(c));
    }
    q
}

/// Percent-encodes a query value (a slug, a search term, a JSON cursor).
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Fetching
// ---------------------------------------------------------------------------------------------------------------

/// GETs JSON; `None` on 404 (a channel or clip that does not exist).
fn get_json(agent: &Agent, url: &str) -> anyhow::Result<Option<Value>> {
    match agent.get(url).set("Accept", "application/json").call() {
        Ok(r) => Ok(Some(read_json(r)?)),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(e) => Err(http::sanitize_error(e)),
    }
}

pub(crate) fn get_found(agent: &Agent, url: &str) -> anyhow::Result<Value> {
    get_json(agent, url)?.with_context(|| format!("Kick: not found: {}", http::strip_query(url)))
}

/// POSTs a JSON body and reads the JSON answer (the realtime handshake, the VOD playback).
pub(crate) fn post_json(agent: &Agent, url: &str, body: &Value) -> anyhow::Result<Value> {
    match agent.post(url).set("Accept", "application/json").set("Content-Type", "application/json").send_string(&body.to_string()) {
        Ok(r) => read_json(r),
        Err(e) => Err(http::sanitize_error(e)),
    }
}

fn read_json(r: ureq::Response) -> anyhow::Result<Value> {
    let mut s = String::new();
    r.into_reader().take(16 * 1024 * 1024).read_to_string(&mut s)?;
    serde_json::from_str(&s).map_err(|_| anyhow::anyhow!("Kick sent something unexpected"))
}

/// A channel page; `None` when there is no such channel.
pub fn channel(agent: &Agent, slug: &str) -> anyhow::Result<Option<Channel>> {
    Ok(get_json(agent, &format!("{SITE}/api/v2/channels/{}", enc(slug)))?.map(|v| parse_channel(&v)))
}

/// Asks Kick for `slug`'s channel and returns its live master (`None`: offline). [`crate::livesrc`] uses it.
pub fn live_master(agent: &Agent, slug: &str) -> anyhow::Result<Option<String>> {
    let v = get_found(agent, &format!("{SITE}/api/v2/channels/{}", enc(slug)))?;
    Ok(live_master_of(&v))
}

/// Live channels, most watched first, optionally of one category (its slug). Kick ignores the language in the
/// path today (`en`, `es` and `xx` give the same mixed list), so it is not asked for.
pub fn livestreams(agent: &Agent, category: Option<&str>, page: u32, limit: u32) -> anyhow::Result<LivePage> {
    let mut url = format!("{SITE}/stream/livestreams/en?page={page}&limit={limit}&sort=desc");
    if let Some(c) = category {
        url.push_str("&subcategory=");
        url.push_str(&enc(c));
    }
    Ok(parse_live_page(&get_found(agent, &url)?))
}

/// The six top categories.
pub fn parent_categories(agent: &Agent) -> anyhow::Result<Vec<ParentCategory>> {
    Ok(parse_parent_categories(&get_found(agent, &format!("{SITE}/api/v1/categories"))?))
}

/// Categories, most watched first.
pub fn categories(agent: &Agent, page: u32, limit: u32) -> anyhow::Result<CategoryPage> {
    Ok(parse_category_page(&get_found(agent, &format!("{SITE}/api/v1/subcategories?limit={limit}&page={page}"))?))
}

/// Channels and categories matching a part of a name; empty below [`SEARCH_MIN`] characters, without asking.
pub fn search(agent: &Agent, term: &str) -> anyhow::Result<SearchResult> {
    if !searchable(term) {
        return Ok(SearchResult::default());
    }
    Ok(parse_search(&get_found(agent, &format!("{SITE}/api/search?searched_word={}", enc(term.trim())))?))
}

/// A channel's past broadcasts, newest first.
pub fn videos(agent: &Agent, slug: &str) -> anyhow::Result<Vec<Video>> {
    Ok(parse_videos(&get_found(agent, &format!("{SITE}/api/v2/channels/{}/videos", enc(slug)))?))
}

/// The playback addresses of a past broadcast (its [`Video::uuid`]). The body is the one yt-dlp's Kick extractor
/// sends; ureq + rustls is answered without a browser's TLS fingerprint.
pub fn vod_playback(agent: &Agent, uuid: &str) -> anyhow::Result<VodPlayback> {
    let body = json!({"video_player": {"player": {}}, "video_session": {}, "user_session": {"non_personalised_ads": true}});
    let url = format!("{WEB}/api/v1/stream/{}/playback", enc(uuid));
    let v = post_json(agent, &url, &body)?;
    match parse_vod_playback(&v) {
        Some(p) => Ok(p),
        None => bail!("Kick: no VOD address for {uuid}"),
    }
}

/// A channel's clips.
pub fn channel_clips(agent: &Agent, slug: &str, sort: ClipSort, time: ClipTime, cursor: Option<&str>) -> anyhow::Result<ClipPage> {
    Ok(parse_clip_page(&get_found(agent, &format!("{SITE}/api/v2/channels/{}/clips?{}", enc(slug), clip_query(sort, time, cursor)))?))
}

/// Clips from all of Kick.
pub fn clips(agent: &Agent, sort: ClipSort, time: ClipTime, cursor: Option<&str>) -> anyhow::Result<ClipPage> {
    Ok(parse_clip_page(&get_found(agent, &format!("{SITE}/api/v2/clips?{}", clip_query(sort, time, cursor)))?))
}

/// One clip; `None` when it is gone.
pub fn clip(agent: &Agent, id: &str) -> anyhow::Result<Option<Clip>> {
    Ok(get_json(agent, &format!("{SITE}/api/v2/clips/{}", enc(id)))?.and_then(|v| parse_clip(&v)))
}

/// The emote sets a channel's chat can show.
pub fn emote_sets(agent: &Agent, slug: &str) -> anyhow::Result<Vec<EmoteSet>> {
    Ok(parse_emote_sets(&get_found(agent, &format!("{SITE}/emotes/{}", enc(slug)))?))
}

/// An emote's picture and its format.
pub fn emote_image(agent: &Agent, id: u64) -> anyhow::Result<(Vec<u8>, ImageFormat)> {
    let b = http::get_bytes(agent, &emote_url(id))?;
    let f = image_format(&b).with_context(|| format!("emote {id}: not an image"))?;
    Ok((b, f))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fx(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
    }

    #[test]
    fn live_only_with_a_livestream() {
        let url = "https://x.playback.live-video.net/api/video/v1/c.m3u8?token=t";
        assert_eq!(live_master_of(&json!({ "livestream": { "is_live": true }, "playback_url": url })).as_deref(), Some(url));
        assert_eq!(live_master_of(&json!({ "livestream": null, "playback_url": url })), None);
        assert_eq!(live_master_of(&json!({ "livestream": {}, "playback_url": "http://plain" })), None);
    }

    #[test]
    fn live_master_from_real_channel_pages() {
        let m = live_master_of(&fx("kick_channel_live.json")).unwrap();
        assert!(m.starts_with("https://") && m.contains(".playback.live-video.net/"), "{m}");
        assert_eq!(live_master_of(&fx("kick_channel_offline.json")), None);
    }

    #[test]
    fn channel_live() {
        let c = parse_channel(&fx("kick_channel_live.json"));
        assert_eq!((c.id, c.user_id, c.slug.as_str(), c.username.as_str()), (669746, 690420, "streamer1", "streamer1"));
        assert_eq!(c.followers, 5791719, "followers_count is a string here");
        assert!(c.verified && c.vod_enabled);
        assert_eq!(c.chatroom_id, Some(669512));
        assert!(c.profile_pic.starts_with("https://files.kick.com/images/user/690420/"));
        assert!(c.offline_banner.starts_with("https://files.kick.com/"));
        let l = c.livestream.unwrap();
        assert_eq!((l.id, l.channel_id, l.viewers), (143450571, 669746, 81600));
        assert_eq!(l.slug, "streamer1", "filled from the channel around it");
        assert_eq!(l.language, "Spanish");
        assert_eq!(l.started_at, "2026-12-12 21:02:14");
        assert_eq!(l.thumbnail, "", "null on the channel page");
        assert_eq!(l.category_name(), "Special Events");
        assert_eq!(l.categories[0].parent, "irl");
        assert_eq!(c.recent_categories[0].slug, "special-events");
    }

    #[test]
    fn channel_offline() {
        let c = parse_channel(&fx("kick_channel_offline.json"));
        assert_eq!((c.id, c.slug.as_str()), (668, "streamer2"));
        assert_eq!(c.followers, 1975624);
        assert!(c.livestream.is_none());
        assert_eq!(c.chatroom_id, Some(668));
        assert_eq!(c.offline_banner, "", "null");
        assert!(c.banner.starts_with("https://files.kick.com/images/channel/668/"));
    }

    #[test]
    fn not_found_body() {
        let v = fx("kick_not_found.json");
        assert_eq!(v["status"], 404);
        let c = parse_channel(&v);
        assert_eq!((c.id, c.slug.as_str(), c.livestream.is_none()), (0, "", true));
    }

    #[test]
    fn live_list() {
        let p = parse_live_page(&fx("kick_livestreams.json"));
        assert_eq!(p.next_page, Some(2));
        assert_eq!(p.streams.len(), 2);
        let s = &p.streams[0];
        assert_eq!((s.slug.as_str(), s.username.as_str(), s.channel_id), ("streamer1", "streamer1", 669746));
        assert_eq!(s.viewers, 83022);
        assert!(s.profile_pic.starts_with("https://files.kick.com/"), "`profilepic` in this endpoint");
        assert!(s.thumbnail.starts_with("https://web.kick.com/api/v1/channels/669746/thumbnail"));
        assert_eq!(s.category_name(), "Special Events");
        assert_eq!(p.streams[1].slug, "streamer3");
        assert!(p.streams.iter().all(|s| !s.title.is_empty() && !s.language.is_empty()));
    }

    #[test]
    fn categories_and_subcategories() {
        let top = parse_parent_categories(&fx("kick_categories.json"));
        assert_eq!(top.iter().map(|c| c.slug.as_str()).collect::<Vec<_>>(), ["games", "irl", "music", "gambling", "creative", "alternative"]);
        assert_eq!(top[0].icon, "🕹️");
        let p = parse_category_page(&fx("kick_subcategories.json"));
        assert_eq!(p.next_page, Some(2));
        let c = &p.categories[0];
        assert_eq!((c.id, c.name.as_str(), c.slug.as_str(), c.parent.as_str()), (15, "Just Chatting", "just-chatting", "irl"));
        assert_eq!(c.viewers, 299325);
        assert!(!c.is_mature);
        assert!(c.banner.starts_with("https://files.kick.com/images/subcategories/15/"), "`url` of the banner");
    }

    #[test]
    fn search_results() {
        let r = parse_search(&fx("kick_search.json"));
        assert_eq!(r.channels.len(), 2);
        let c = &r.channels[0];
        assert_eq!((c.slug.as_str(), c.username.as_str()), ("streamer4", "streamer4"));
        assert!(c.followers > 0, "followersCount is a number here");
        assert!(c.profile_pic.starts_with("https://files.kick.com/"), "`profilePic` in search");
        assert!(!c.is_live && r.channels[1].is_live);
        assert_eq!(r.categories[0].slug, "fortnite-zero-build");
        assert_eq!(r.categories[0].parent, "games");
        assert!(r.categories[0].banner.starts_with("https://files.kick.com/"), "`src` of the banner");
    }

    #[test]
    fn search_needs_three_characters() {
        assert!(!searchable("ad"));
        assert!(!searchable("  ad  "));
        assert!(searchable("adi"));
        assert!(searchable("ñño"), "characters, not bytes");
        // Below the minimum it answers empty without asking (an agent that cannot connect proves it).
        let a = http::agent("test");
        assert_eq!(search(&a, "ab").unwrap(), SearchResult::default());
    }

    #[test]
    fn vods() {
        let v = parse_videos(&fx("kick_videos.json"));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].uuid, "01a2676d-9e98-72ff-9889-0a9285168dce");
        assert_eq!(v[0].duration_s, 30951, "milliseconds in the answer");
        assert_eq!(v[0].views, 72992);
        assert!(v[0].is_mature && !v[0].is_live);
        assert_eq!(v[0].started_at, "2026-12-11 23:26:07");
        assert_eq!(v[0].categories[0].slug, "just-chatting");
        assert!(v[0].thumbnail.starts_with("https://"));
    }

    #[test]
    fn vod_playback_answer() {
        let p = parse_vod_playback(&fx("kick_vod_playback.json")).unwrap();
        assert!(p.vod.starts_with("https://web.kick.com/api/v1/stream/manifest.m3u8?init="));
        assert_eq!((p.status.as_str(), p.duration_s, p.dvr.as_str()), ("vod", 30880, ""));
        let shown = format!("{p:?}");
        assert!(!shown.contains("init="), "the signed address leaks in Debug: {shown}");
        assert_eq!(parse_vod_playback(&json!({"playback_url": {"vod": ""}})), None);
    }

    #[test]
    fn clip_lists() {
        let p = parse_clip_page(&fx("kick_clips.json"));
        assert_eq!(p.clips.len(), 2);
        assert_eq!(p.next_cursor.as_deref(), Some(r#"{"view":0,"id":"clip_01M9NK2S2VVV777BJEA91TR8JR"}"#));
        let c = &p.clips[0];
        assert_eq!(c.id, "clip_01M9P8J5S8FXBR6XTWQFFDKGJ6");
        assert!(c.clip_url.starts_with("https://clips.kick.com/") && c.clip_url.ends_with(".m3u8"), "{}", c.clip_url);
        assert_eq!((c.duration_s, c.category.as_str(), c.category_slug.as_str()), (37, "Just Chatting", "just-chatting"));
        assert_eq!((c.channel_slug.as_str(), c.creator.as_str()), ("streamer2", "streamer6"));
        assert!(c.is_mature);
        assert!(c.channel_pic.starts_with("https://files.kick.com/"), "`profile_picture` in clips");
        assert_eq!(c.vod_uuid, None, "lists leave the VOD out");
    }

    #[test]
    fn one_clip() {
        let c = parse_clip(&fx("kick_clip.json")).unwrap();
        assert_eq!(c.id, "clip_01M9KX6BG11PE735SZKTB26B9Q");
        assert_eq!(c.vod_uuid.as_deref(), Some("01a26154-eb88-71f2-a5ab-c8b8273fbea0"));
        assert_eq!((c.vod_starts_at, c.views), (1116, 13383));
        assert_eq!(parse_clip(&json!({"error": "Not Found"})), None);
    }

    #[test]
    fn clip_query_encodes_the_cursor() {
        assert_eq!(clip_query(ClipSort::Views, ClipTime::Day, None), "sort=view&time=day");
        assert_eq!(clip_query(ClipSort::Date, ClipTime::All, Some(r#"{"view":0}"#)), "sort=date&time=all&cursor=%7B%22view%22%3A0%7D");
    }

    #[test]
    fn emotes() {
        let s = parse_emote_sets(&fx("kick_emotes.json"));
        assert_eq!(s.iter().map(|s| (s.id.as_str(), s.name.as_str())).collect::<Vec<_>>(), [("668", "streamer2"), ("Global", "Global"), ("Emoji", "Emojis")]);
        assert_eq!(s[0].emotes[0], Emote { id: 1153261, name: "streamer2LK".into(), subscribers_only: false });
        assert!(s[0].emotes[1].subscribers_only);
        assert_eq!(s[2].emotes[0].name, "emojiAngel");
        assert_eq!(emote_url(1153261), "https://files.kick.com/emotes/1153261/fullsize");
    }

    #[test]
    fn image_formats_by_bytes() {
        assert_eq!(image_format(b"GIF89a\x46\x00"), Some(ImageFormat::Gif));
        assert_eq!(image_format(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), Some(ImageFormat::Png));
        assert_eq!(image_format(b"RIFF\x10\0\0\0WEBPVP8 "), Some(ImageFormat::Webp));
        assert_eq!(image_format(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImageFormat::Jpeg));
        assert_eq!(image_format(b"<html>"), None);
        assert_eq!(image_format(b""), None);
    }

    /// Asks the real Kick once per endpoint: `cargo test -p ok-core kick -- --ignored`.
    #[test]
    #[ignore = "network"]
    fn online_every_endpoint() {
        let a = http::agent(concat!("octane-kick/", env!("CARGO_PKG_VERSION")));
        let live = livestreams(&a, None, 1, 4).unwrap();
        assert!(!live.streams.is_empty());
        let slug = live.streams[0].slug.clone();
        let ch = channel(&a, &slug).unwrap().unwrap();
        assert!(ch.livestream.is_some() && ch.chatroom_id.is_some());
        assert!(live_master(&a, &slug).unwrap().is_some());
        assert_eq!(channel(&a, "zzzz-no-such-channel-999").unwrap(), None);
        let cat = &live.streams[0].categories[0].slug;
        assert!(livestreams(&a, Some(cat), 1, 4).unwrap().streams.iter().all(|s| s.categories.iter().any(|c| &c.slug == cat)));
        assert_eq!(parent_categories(&a).unwrap().len(), 6);
        assert!(!categories(&a, 1, 6).unwrap().categories.is_empty());
        let r = search(&a, "fortn").unwrap();
        assert!(!r.categories.is_empty());
        let v = videos(&a, &slug).unwrap();
        let vod = v.iter().find(|v| !v.is_live).or(v.first()).expect("a VOD");
        assert!(vod_playback(&a, &vod.uuid).unwrap().vod.starts_with("https://"));
        let c = clips(&a, ClipSort::Views, ClipTime::Day, None).unwrap();
        let next = clips(&a, ClipSort::Views, ClipTime::Day, c.next_cursor.as_deref()).unwrap();
        assert_ne!(c.clips.first().map(|c| &c.id), next.clips.first().map(|c| &c.id), "the cursor moves on");
        assert!(clip(&a, &c.clips[0].id).unwrap().is_some());
        let _ = channel_clips(&a, &slug, ClipSort::Date, ClipTime::All, None).unwrap();
        let sets = emote_sets(&a, &slug).unwrap();
        let e = sets.iter().flat_map(|s| &s.emotes).next().expect("an emote");
        let (bytes, _) = emote_image(&a, e.id).unwrap();
        assert!(!bytes.is_empty());
    }

    #[test]
    fn loose_numbers_and_encoding() {
        assert_eq!(num(&json!("1975624")), 1975624);
        assert_eq!(num(&json!(9392)), 9392);
        assert_eq!(num(&json!(null)), 0);
        assert_eq!(enc("fortn ite/ñ"), "fortn%20ite%2F%C3%B1");
    }
}
