// Copied from octane-twitch crates/ot-core/src/vod.rs @707dd4c
//! A channel's past broadcasts and clips, one past broadcast, and the player's live line, from Kick's web API
//! ([`crate::kick`]) in the shapes the screens already draw (bolli-twitch's `Video`, `Clip`, `Shelf`).
//!
//! A Kick video's id here is its uuid: what its playback is asked by ([`crate::kick::vod_playback`]). Kick has no
//! single-video endpoint (`api/v1/video/{uuid}` and `api/v2/video/{uuid}` are 404), so one video is found in its
//! channel's list.

use crate::http::Agent;
use crate::kick;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoKind {
    Archive,
    Highlight,
    Upload,
}

impl VideoKind {
    pub fn as_str(self) -> &'static str {
        match self {
            VideoKind::Archive => "archive",
            VideoKind::Highlight => "highlight",
            VideoKind::Upload => "upload",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipPeriod {
    LastDay,
    LastWeek,
    LastMonth,
    AllTime,
}

impl ClipPeriod {
    pub fn kick(self) -> kick::ClipTime {
        match self {
            ClipPeriod::LastDay => kick::ClipTime::Day,
            ClipPeriod::LastWeek => kick::ClipTime::Week,
            ClipPeriod::LastMonth => kick::ClipTime::Month,
            ClipPeriod::AllTime => kick::ClipTime::All,
        }
    }
}

/// A past broadcast (bolli `api/types.ts` `Video`; Kick has only past broadcasts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Video {
    /// Kick's video uuid.
    pub id: String,
    pub title: String,
    pub channel_login: String,
    pub channel_name: String,
    pub game: String,
    pub preview: String,
    pub length_seconds: u64,
    pub views: u64,
    /// When it began (`2026-12-11 23:26:07`, UTC).
    pub published_at: String,
    pub kind: VideoKind,
    /// Where the account stopped watching in seconds (Kick does not say: always None; the TV keeps its own).
    pub position: Option<u64>,
    pub mature: bool,
    pub restricted: bool,
    /// Still being recorded (the channel is live).
    pub recording: bool,
}

/// A clip (bolli `api/types.ts` `Clip`, plus curator).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    /// Kick's clip id (`clip_01…`).
    pub slug: String,
    pub title: String,
    pub channel_login: String,
    pub channel_name: String,
    pub curator_login: String,
    pub curator_name: String,
    pub game: String,
    pub thumbnail: String,
    pub duration_seconds: u64,
    pub views: u64,
    pub created_at: String,
    /// The past broadcast it was cut from and offset ("Watch Full Video"), when Kick says (one clip's own page).
    pub video_id: Option<String>,
    pub video_offset: Option<u64>,
    pub mature: bool,
    pub restricted: bool,
    /// The HLS master on `clips.kick.com`.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfItem {
    Video(Video),
    Clip(Clip),
}

/// One row of a channel's video page (`api/types.ts` `Shelf`). `title` is English, to translate when drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shelf {
    pub id: String,
    pub title: String,
    pub items: Vec<ShelfItem>,
}

/// The video/clip data of a channel page (bolli `api/channel.ts` `ChannelPage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelVideos {
    pub login: String,
    pub display_name: String,
    /// Newest finished video: what "Watch Latest Video" plays on an offline channel.
    pub latest: Option<Video>,
    /// Non-empty video/clip rows.
    pub shelves: Vec<Shelf>,
}

/// Fills `{width}x{height}` in a template URL, or swaps an existing `-WxH.ext` suffix (bolli `api/pictures.ts`
/// `sized`). Kick's pictures have neither and come back as they are.
pub fn sized(url: &str, width: u32, height: u32) -> String {
    if url.is_empty() {
        return String::new();
    }
    let dim = format!("{width}x{height}");
    if url.contains("{width}x{height}") {
        return url.replace("{width}x{height}", &dim);
    }
    if let Some(dot) = url.rfind('.') {
        let (stem, ext) = url.split_at(dot);
        if ext.len() >= 2 && ext[1..].bytes().all(|b| b.is_ascii_alphanumeric()) {
            if let Some(dash) = stem.rfind('-') {
                let maybe_dim = &stem[dash + 1..];
                if let Some((w, h)) = maybe_dim.split_once('x') {
                    if !w.is_empty() && !h.is_empty() && w.bytes().all(|b| b.is_ascii_digit()) && h.bytes().all(|b| b.is_ascii_digit()) {
                        return format!("{}-{dim}{ext}", &stem[..dash]);
                    }
                }
            }
        }
    }
    url.to_string()
}

pub fn video_of(v: &kick::Video, login: &str, name: &str) -> Video {
    Video {
        id: v.uuid.clone(),
        title: v.title.clone(),
        channel_login: login.to_string(),
        channel_name: if name.is_empty() { login.to_string() } else { name.to_string() },
        game: v.categories.first().map(|c| c.name.clone()).unwrap_or_default(),
        // (Kick gives every video its channel's current picture, at 720 high: asked at the cards' 360)
        preview: v.thumbnail.replace("?height=720", "?height=360"),
        length_seconds: v.duration_s,
        views: v.views,
        published_at: v.started_at.clone(),
        kind: VideoKind::Archive,
        position: None,
        mature: v.is_mature,
        restricted: false,
        recording: v.is_live,
    }
}

pub fn clip_of(c: &kick::Clip) -> Clip {
    Clip {
        slug: c.id.clone(),
        title: c.title.clone(),
        channel_login: c.channel_slug.clone(),
        channel_name: if c.channel_name.is_empty() { c.channel_slug.clone() } else { c.channel_name.clone() },
        curator_login: c.creator.clone(),
        curator_name: c.creator.clone(),
        game: c.category.clone(),
        thumbnail: c.thumbnail.clone(),
        duration_seconds: c.duration_s,
        views: c.views,
        created_at: c.created_at.clone(),
        video_offset: c.vod_uuid.as_ref().map(|_| c.vod_starts_at),
        video_id: c.vod_uuid.clone(),
        mature: c.is_mature,
        restricted: false,
        url: c.clip_url.clone(),
    }
}

/// A channel page's rows: its past broadcasts, then its most viewed clips. Pure.
pub fn channel_videos_of(login: &str, name: &str, videos: &[kick::Video], clips: &[kick::Clip]) -> ChannelVideos {
    let videos: Vec<Video> = videos.iter().map(|v| video_of(v, login, name)).collect();
    let mut shelves = Vec::new();
    if !videos.is_empty() {
        shelves.push(Shelf { id: "videos".into(), title: "Past Videos".into(), items: videos.iter().cloned().map(ShelfItem::Video).collect() });
    }
    if !clips.is_empty() {
        shelves.push(Shelf { id: "clips".into(), title: "Popular Clips".into(), items: clips.iter().map(|c| ShelfItem::Clip(clip_of(c))).collect() });
    }
    ChannelVideos {
        login: login.to_string(),
        display_name: name.to_string(),
        latest: videos.iter().find(|v| !v.recording).cloned(),
        shelves,
    }
}

/// A channel page's rows (two asks: the videos, then the clips; clips failing leaves the videos).
pub fn channel_videos(agent: &Agent, login: &str, name: &str) -> anyhow::Result<ChannelVideos> {
    let videos = kick::videos(agent, login)?;
    let clips = kick::channel_clips(agent, login, kick::ClipSort::Views, kick::ClipTime::All, None).map(|p| p.clips).unwrap_or_default();
    Ok(channel_videos_of(login, name, &videos, &clips))
}

/// One past broadcast of a channel, found in its list.
pub fn video(agent: &Agent, login: &str, id: &str) -> anyhow::Result<Video> {
    kick::videos(agent, login)?
        .iter()
        .find(|v| v.uuid == id)
        .map(|v| video_of(v, login, login))
        .ok_or_else(|| anyhow::anyhow!("no video {id} on {login}"))
}

/// A channel's past broadcasts, newest first, `first` of them.
pub fn videos(agent: &Agent, login: &str, first: usize) -> anyhow::Result<Vec<Video>> {
    Ok(kick::videos(agent, login)?.iter().take(first).map(|v| video_of(v, login, login)).collect())
}

/// A channel's most viewed clips of a period, `first` of them.
pub fn clips(agent: &Agent, login: &str, period: ClipPeriod, first: usize) -> anyhow::Result<Vec<Clip>> {
    Ok(kick::channel_clips(agent, login, kick::ClipSort::Views, period.kick(), None)?.clips.iter().take(first).map(clip_of).collect())
}

/// What changed on the player's live line (bolli api/channel.ts liveInfo): the broadcast's id, title, viewers, when
/// it began, its category, and its recording as it goes (the channel's newest past broadcast still recording).
/// None: the channel is offline.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveUpdate {
    pub id: String,
    pub title: String,
    pub viewers: u64,
    pub started_at: String,
    pub game: String,
    pub archive: Option<crate::history::Recording>,
}

/// Pure: the channel page and its videos (the first one records while it is live).
pub fn live_update_of(c: &kick::Channel, videos: &[kick::Video]) -> Option<LiveUpdate> {
    let l = c.livestream.as_ref()?;
    let archive = videos.first().filter(|v| v.is_live).map(|v| crate::history::Recording { id: v.uuid.clone(), created_at: v.started_at.clone() });
    Some(LiveUpdate { id: l.id.to_string(), title: l.title.clone(), viewers: l.viewers, started_at: l.started_at.clone(), game: l.category_name().to_string(), archive })
}

pub fn live_info(agent: &Agent, login: &str) -> anyhow::Result<Option<LiveUpdate>> {
    let Some(c) = kick::channel(agent, login)? else { return Ok(None) };
    if c.livestream.is_none() {
        return Ok(None);
    }
    let videos = kick::videos(agent, login).unwrap_or_default();
    Ok(live_update_of(&c, &videos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn fx(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
    }

    #[test]
    fn sized_template_and_already_sized() {
        assert_eq!(sized("https://a/thumb0-{width}x{height}.jpg", 320, 180), "https://a/thumb0-320x180.jpg");
        assert_eq!(sized("https://a/thumb0-320x180.jpg", 1280, 720), "https://a/thumb0-1280x720.jpg");
        let kick = "https://web.kick.com/api/v1/channels/668/thumbnail.jpeg?height=720";
        assert_eq!(sized(kick, 1280, 720), kick);
        let pic = "https://files.kick.com/images/user/1/profile_image/conversion/2b9d7205-908d-4f77-bc1d-8a3130b5b816-fullsize.webp";
        assert_eq!(sized(pic, 300, 300), pic);
        assert_eq!(sized("", 1, 1), "");
    }

    #[test]
    fn channel_page_rows() {
        let v = kick::parse_videos(&fx("kick_videos.json"));
        let c = kick::parse_clip_page(&fx("kick_clips.json")).clips;
        let p = channel_videos_of("streamer2", "Streamer2", &v, &c);
        assert_eq!(p.shelves.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Past Videos", "Popular Clips"]);
        let ShelfItem::Video(first) = &p.shelves[0].items[0] else { panic!() };
        assert_eq!(first.id, "01a2676d-9e98-72ff-9889-0a9285168dce", "the uuid: what playback takes");
        assert_eq!((first.length_seconds, first.game.as_str(), first.channel_name.as_str()), (30951, "Just Chatting", "Streamer2"));
        assert!(first.mature && !first.recording);
        assert!(first.preview.ends_with("thumbnail.jpeg?height=360"), "{}", first.preview);
        assert_eq!(p.latest.as_ref().map(|v| v.id.as_str()), Some(first.id.as_str()));
        let ShelfItem::Clip(clip) = &p.shelves[1].items[0] else { panic!() };
        assert!(clip.url.ends_with(".m3u8"));
        assert_eq!(clip.video_id, None);
        assert!(channel_videos_of("x", "x", &[], &[]).shelves.is_empty());
    }

    #[test]
    fn a_clip_knows_its_broadcast() {
        let c = clip_of(&kick::parse_clip(&fx("kick_clip.json")).unwrap());
        assert_eq!(c.video_id.as_deref(), Some("01a26154-eb88-71f2-a5ab-c8b8273fbea0"));
        assert_eq!(c.video_offset, Some(1116));
    }

    #[test]
    fn live_line_with_its_recording() {
        let ch = kick::parse_channel(&fx("kick_channel_live.json"));
        let mut v = kick::parse_videos(&fx("kick_videos.json"));
        let u = live_update_of(&ch, &v).unwrap();
        assert_eq!((u.id.as_str(), u.viewers, u.game.as_str()), ("143450571", 81600, "Special Events"));
        assert_eq!(u.archive, None, "the newest video is not recording");
        v[0].is_live = true;
        assert_eq!(live_update_of(&ch, &v).unwrap().archive.map(|r| r.id), Some(v[0].uuid.clone()));
        assert_eq!(live_update_of(&kick::parse_channel(&fx("kick_channel_offline.json")), &v), None);
    }
}
