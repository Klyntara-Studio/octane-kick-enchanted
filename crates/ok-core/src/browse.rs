// Copied from octane-twitch crates/ot-core/src/browse.rs @707dd4c
//! Browse (categories), a category's live channels, the popular live list, search and a channel's header, from
//! Kick's web API ([`crate::kick`]) in the shapes the screens already draw.

use crate::http::Agent;
use crate::kick;

/// A live channel as a card shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveStream {
    /// The channel's slug.
    pub login: String,
    /// The display name.
    pub name: String,
    pub viewers: u64,
    /// The category's name.
    pub game: String,
    pub title: String,
    /// The live preview picture.
    pub image: String,
    /// Kick's language name («English»).
    pub language: String,
    pub mature: bool,
}

/// A live channel's preview at 360 px high (Kick answers 400 below about that; `?height=720` is what the site asks).
pub fn live_preview(channel_id: u64) -> String {
    format!("{}/api/v1/channels/{channel_id}/thumbnail.jpeg?height=360", kick::WEB)
}

impl LiveStream {
    pub fn of(s: &kick::Livestream) -> LiveStream {
        LiveStream {
            login: s.slug.clone(),
            name: if s.username.is_empty() { s.slug.clone() } else { s.username.clone() },
            viewers: s.viewers,
            game: s.category_name().to_string(),
            title: s.title.clone(),
            image: live_preview(s.channel_id),
            language: s.language.clone(),
            mature: s.is_mature,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Category {
    /// Kick's slug: what a category's live list is asked by.
    pub name: String,
    pub display_name: String,
    pub viewers: u64,
    /// Box art URL.
    pub box_art: String,
    pub mature: bool,
}

impl Category {
    pub fn of(c: &kick::Category) -> Category {
        Category { name: c.slug.clone(), display_name: c.name.clone(), viewers: c.viewers, box_art: c.banner.clone(), mature: c.is_mature }
    }
}

#[derive(Debug, Clone)]
pub struct ChannelHit {
    pub login: String,
    pub name: String,
    pub avatar: String,
    /// Live now (search says only that; the stream itself is on the channel page).
    pub live: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SearchResults {
    pub channels: Vec<ChannelHit>,
    pub categories: Vec<Category>,
}

/// A row of Search's list while typing (bolli api/suggest.ts): a term, a category or a channel.
#[derive(Debug, Clone, PartialEq)]
pub enum SuggestKind {
    Term,
    Category,
    Channel { live: bool },
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    /// A channel's slug, a category's slug, or the term.
    pub text: String,
    /// What the row shows (a channel's or category's name; the term).
    pub label: String,
    pub kind: SuggestKind,
    /// The part of `label` the typed text matched: [start, end) in chars.
    pub start: usize,
    pub end: usize,
    pub image: String,
}

/// The most watched categories (Kick's subcategories), `n` of them.
pub fn top_categories(agent: &Agent, n: u32) -> anyhow::Result<Vec<Category>> {
    Ok(kick::categories(agent, 1, n)?.categories.iter().map(Category::of).collect())
}

/// A category's live channels, most watched first (`slug`: [`Category::name`]).
pub fn category_streams(agent: &Agent, slug: &str, n: u32) -> anyhow::Result<Vec<LiveStream>> {
    Ok(kick::livestreams(agent, Some(slug), 1, n)?.streams.iter().map(LiveStream::of).collect())
}

/// Kick's live list gives at most this many a page, whatever `limit` asks (checked 2026-12-13).
pub const LIVE_PAGE: u32 = 32;

/// The most watched live channels, `n` of them, a page of [`LIVE_PAGE`] at a time.
pub fn top_streams(agent: &Agent, n: u32) -> anyhow::Result<Vec<LiveStream>> {
    let mut out: Vec<LiveStream> = Vec::new();
    let mut page = Some(1);
    while let Some(p) = page.filter(|_| (out.len() as u32) < n) {
        let got = kick::livestreams(agent, None, p, LIVE_PAGE)?;
        if got.streams.is_empty() {
            break;
        }
        // (a channel can move up a page between two asks: kept once)
        for s in got.streams.iter().map(LiveStream::of) {
            if !out.iter().any(|o| o.login == s.login) {
                out.push(s);
            }
        }
        page = got.next_page;
    }
    out.truncate(n as usize);
    Ok(out)
}

/// Kick's language name for the app's language. Kick's live list ignores the language it is asked for, so Home
/// picks by this name itself.
pub fn kick_language(lang: crate::i18n::Lang) -> &'static str {
    use crate::i18n::Lang;
    match lang {
        Lang::EsEs => "Spanish",
        Lang::Fr => "French",
        Lang::Ru => "Russian",
        Lang::En => "English",
    }
}

/// Of a live list, the channels in `language`, at most `n`, in their order.
pub fn in_language(streams: &[LiveStream], language: &str, n: usize) -> Vec<LiveStream> {
    streams.iter().filter(|s| s.language == language).take(n).cloned().collect()
}

pub fn search_results_of(r: &kick::SearchResult) -> SearchResults {
    SearchResults {
        channels: r
            .channels
            .iter()
            .map(|c| ChannelHit {
                login: c.slug.clone(),
                name: if c.username.is_empty() { c.slug.clone() } else { c.username.clone() },
                avatar: c.profile_pic.clone(),
                live: c.is_live,
            })
            .collect(),
        categories: r.categories.iter().map(Category::of).collect(),
    }
}

/// Channels and categories for a term; empty below [`kick::SEARCH_MIN`] characters.
pub fn search(agent: &Agent, term: &str) -> anyhow::Result<SearchResults> {
    Ok(search_results_of(&kick::search(agent, term)?))
}

/// Where `typed` sits in `label`, ignoring case: [start, end) in chars (0, 0 when it does not).
fn matched(label: &str, typed: &str) -> (usize, usize) {
    let (l, t) = (label.to_lowercase(), typed.trim().to_lowercase());
    match l.find(&t) {
        Some(b) if !t.is_empty() => {
            let start = l[..b].chars().count();
            (start, start + t.chars().count())
        }
        _ => (0, 0),
    }
}

/// Search's list while typing, from search itself (Kick has no suggestion endpoint): live channels first, then
/// categories, then the other channels. Pure.
pub fn suggestions_of(r: &SearchResults, typed: &str, n: usize) -> Vec<Suggestion> {
    let channel = |c: &ChannelHit| {
        let (start, end) = matched(&c.name, typed);
        Suggestion { text: c.login.clone(), label: c.name.clone(), kind: SuggestKind::Channel { live: c.live }, start, end, image: c.avatar.clone() }
    };
    let mut out: Vec<Suggestion> = r.channels.iter().filter(|c| c.live).map(channel).collect();
    out.extend(r.categories.iter().map(|c| {
        let (start, end) = matched(&c.display_name, typed);
        Suggestion { text: c.name.clone(), label: c.display_name.clone(), kind: SuggestKind::Category, start, end, image: c.box_art.clone() }
    }));
    out.extend(r.channels.iter().filter(|c| !c.live).map(channel));
    out.truncate(n);
    out
}

/// Search's list while typing; empty (without asking) below [`kick::SEARCH_MIN`] characters.
pub fn suggest(agent: &Agent, text: &str) -> anyhow::Result<Vec<Suggestion>> {
    if !kick::searchable(text) {
        return Ok(Vec::new());
    }
    Ok(suggestions_of(&search(agent, text)?, text, 7))
}

/// A channel's page (bolli api/channel.ts, the fields its header draws).
#[derive(Debug, Clone, Default)]
pub struct ChannelInfo {
    /// Kick's channel id (Favorites and Watch History keep channels by it).
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub description: String,
    pub avatar: String,
    pub followers: u64,
    pub live: Option<LiveStream>,
    /// Signed in: whether the viewer follows it (Kick follow is not written yet: always None).
    pub followed: Option<bool>,
    /// The chat room (Kick's realtime chat is named after it).
    pub chatroom_id: Option<u64>,
}

pub fn channel_info_of(c: &kick::Channel) -> ChannelInfo {
    ChannelInfo {
        id: c.id.to_string(),
        login: c.slug.clone(),
        display_name: if c.username.is_empty() { c.slug.clone() } else { c.username.clone() },
        description: c.bio.clone(),
        avatar: c.profile_pic.clone(),
        followers: c.followers,
        live: c.livestream.as_ref().map(LiveStream::of),
        followed: None,
        chatroom_id: c.chatroom_id,
    }
}

pub fn channel(agent: &Agent, slug: &str) -> anyhow::Result<ChannelInfo> {
    let c = kick::channel(agent, slug)?.ok_or_else(|| anyhow::anyhow!("no such channel"))?;
    Ok(channel_info_of(&c))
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
    fn live_cards_from_the_live_list() {
        let p = kick::parse_live_page(&fx("kick_livestreams.json"));
        let s = LiveStream::of(&p.streams[0]);
        assert_eq!((s.login.as_str(), s.game.as_str(), s.viewers), ("streamer1", "Special Events", 83022));
        assert_eq!(s.image, "https://web.kick.com/api/v1/channels/669746/thumbnail.jpeg?height=360");
        assert_eq!(s.language, "Spanish");
    }

    #[test]
    fn home_picks_by_language() {
        let p = kick::parse_live_page(&fx("kick_livestreams.json"));
        let all: Vec<LiveStream> = p.streams.iter().map(LiveStream::of).collect();
        use crate::i18n::Lang;
        assert_eq!(in_language(&all, kick_language(Lang::EsEs), 5).len(), 1);
        assert_eq!(in_language(&all, kick_language(Lang::EsEs), 5)[0].login, "streamer1");
        assert!(in_language(&all, kick_language(Lang::Ru), 5).is_empty());
        assert_eq!(kick_language(Lang::En), "English");
        assert_eq!(kick_language(Lang::Fr), "French");
    }

    #[test]
    fn categories_keep_the_slug() {
        let c = Category::of(&kick::parse_category_page(&fx("kick_subcategories.json")).categories[0]);
        assert_eq!((c.name.as_str(), c.display_name.as_str()), ("just-chatting", "Just Chatting"));
        assert!(c.box_art.starts_with("https://files.kick.com/"));
    }

    #[test]
    fn channel_header() {
        let i = channel_info_of(&kick::parse_channel(&fx("kick_channel_live.json")));
        assert_eq!((i.id.as_str(), i.login.as_str(), i.followers), ("669746", "streamer1", 5791719));
        assert_eq!(i.live.as_ref().map(|l| l.game.as_str()), Some("Special Events"));
        assert_eq!(i.chatroom_id, Some(669512));
        assert_eq!(i.followed, None);
        assert!(channel_info_of(&kick::parse_channel(&fx("kick_channel_offline.json"))).live.is_none());
    }

    #[test]
    fn suggestions_from_search() {
        let r = search_results_of(&kick::parse_search(&fx("kick_search.json")));
        let s = suggestions_of(&r, "STREAM", 7);
        // The live channel first, then the two categories, then the offline channel.
        assert_eq!(s.iter().map(|s| s.kind.clone()).collect::<Vec<_>>(), [SuggestKind::Channel { live: true }, SuggestKind::Category, SuggestKind::Category, SuggestKind::Channel { live: false }]);
        assert_eq!((s[0].text.as_str(), s[0].start, s[0].end), ("streamer5", 0, 6));
        assert_eq!(s[1].text, "fortnite-zero-build");
        assert_eq!(s[1].label, "Fortnite Zero Build");
        assert_eq!(suggestions_of(&r, "x", 2).len(), 2);
    }

    #[test]
    fn short_terms_ask_nothing() {
        let a = crate::http::agent("test");
        assert!(suggest(&a, "ab").unwrap().is_empty());
        assert!(search(&a, " a ").unwrap().channels.is_empty());
    }
}
