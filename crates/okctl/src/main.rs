// Copied from octane-twitch crates/otctl/src/main.rs @707dd4c
//! okctl: developer CLI for probing Kick's web API from the PC (and, cross-built, on the TV), through the same
//! ok-core functions the app's screens use. Read-only, no sign-in. Signed addresses are never printed.
//!
//!   okctl top [n]                  live channels by viewers (Home), and those in the app's languages
//!   okctl browse [category-slug]   categories (Browse), and one category's live channels
//!   okctl search <term>            search (3 characters at least) and the suggestions while typing
//!   okctl channel <slug>           a channel's header, its rows (videos, clips) and its live line
//!   okctl vod <uuid>               a past broadcast's master: qualities and whether it still records
//!   okctl clip <id>                a clip's HLS master and its past broadcast
//!   okctl chat <slug> [secs] [poll] a live chat for a while (websocket; `poll`: the REST plan B alone)
//!   okctl replay <slug> <uuid> <s> a past broadcast's chat from second <s> (the replay's first page)
//!   okctl favorites <s1,s2,...>    Favorites' rows for these channels
//!   okctl history <dir>            a Watch History file

use anyhow::{bail, Context, Result};
use ok_core::http::Agent;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = ok_core::http::agent(concat!("okctl/", env!("CARGO_PKG_VERSION")));
    let arg = |i: usize, usage: &str| args.get(i).cloned().with_context(|| usage.to_string());
    match args.first().map(String::as_str) {
        Some("top") => {
            let n = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(10);
            let top = ok_core::browse::top_streams(&a, 4 * ok_core::browse::LIVE_PAGE)?;
            println!("{} live channels in 4 pages", top.len());
            for s in top.iter().take(n) {
                println!("{:24} {:>7}  {:10} {}", s.login, s.viewers, s.language, s.game);
            }
            use ok_core::i18n::Lang;
            for l in [Lang::En, Lang::EsEs, Lang::Fr, Lang::Ru] {
                let k = ok_core::browse::kick_language(l);
                let mine = ok_core::browse::in_language(&top, k, 3);
                println!("{k}: {}", mine.iter().map(|s| s.login.as_str()).collect::<Vec<_>>().join(", "));
            }
        }
        Some("browse") => {
            for c in ok_core::browse::top_categories(&a, 8)? {
                println!("{:32} {:24} {:>7}", c.display_name, c.name, c.viewers);
            }
            if let Some(slug) = args.get(1) {
                for s in ok_core::browse::category_streams(&a, slug, 5)? {
                    println!("  {:24} {:>7}  {}", s.login, s.viewers, s.title.chars().take(50).collect::<String>());
                }
            }
        }
        Some("search") => {
            let term = arg(1, "search <term>")?;
            let r = ok_core::browse::search(&a, &term)?;
            println!("channels: {}", r.channels.iter().take(8).map(|c| format!("{}{}", c.login, if c.live { "*" } else { "" })).collect::<Vec<_>>().join(", "));
            println!("categories: {}", r.categories.iter().take(6).map(|c| c.display_name.clone()).collect::<Vec<_>>().join(", "));
            let sg = ok_core::browse::suggest(&a, &term)?;
            println!("suggest: {}", sg.iter().map(|s| format!("{}[{:?}]", s.label, s.kind)).collect::<Vec<_>>().join(", "));
        }
        Some("channel") => cmd_channel(&a, &arg(1, "channel <slug>")?)?,
        Some("vod") => {
            let id = arg(1, "vod <uuid>")?;
            let m = ok_core::vodplay::vod_master(&a, &id).map_err(|(e, f)| anyhow::anyhow!("{f:?}: {e:#}"))?;
            println!("master {} recording={}", ok_core::http::strip_query(&m.url), m.recording);
            for v in ok_core::hls::parse_master(&m.text, &m.url) {
                println!("variant {:8} {}x{} {:>5.1}fps {:>8}bps {}", v.name, v.width, v.height, v.fps, v.bandwidth, v.codecs);
            }
        }
        Some("clip") => {
            let id = arg(1, "clip <id>")?;
            let c = ok_core::kick::clip(&a, &id)?.context("no such clip")?;
            println!("clip {} ({}s, mature={}) {} | {}", c.id, c.duration_s, c.is_mature, ok_core::http::strip_query(&c.clip_url), c.title);
            if let Some(v) = &c.vod_uuid {
                println!("from video {v} at {}s", c.vod_starts_at);
            }
        }
        Some("chat") => cmd_chat(&a, &arg(1, "chat <slug> [secs] [poll]")?, args.get(2).and_then(|n| n.parse().ok()).unwrap_or(15), args.get(3).is_some_and(|p| p == "poll"))?,
        Some("replay") => {
            let usage = "replay <slug> <uuid> <seconds>";
            let (slug, uuid) = (arg(1, usage)?, arg(2, usage)?);
            let at: u64 = arg(3, usage)?.parse().context(usage)?;
            let ch = ok_core::kick::channel(&a, &slug)?.context("no such channel")?;
            let v = ok_core::kick::videos(&a, &slug)?.into_iter().find(|v| v.uuid == uuid).context("no such video")?;
            let start = ok_core::favorites::parse_iso_ms(&v.started_at);
            let length = (!v.is_live && v.duration_s > 0).then_some(v.duration_s);
            let p = ok_core::centrifugo::replay_page(&a, ch.id, start, &ok_core::vodchat::CommentFrom::Offset(at), length)?;
            println!("{} messages, read to {:?}s, next {:?}", p.comments.len(), p.reach, p.next.is_some());
            for c in p.comments.iter().take(20) {
                println!("{:>6}s {}: {}", c.at, c.message.shown_name, chat_text(&c.message));
            }
        }
        Some("favorites") => cmd_favorites(&a, &arg(1, "favorites <slug1,slug2,...>")?)?,
        Some("history") => cmd_history(&arg(1, "history <dir>")?)?,
        _ => bail!("usage: okctl top [n] | browse [category] | search <term> | channel <slug> | vod <uuid> | clip <id> | chat <slug> [secs] [poll] | replay <slug> <uuid> <s> | favorites <s1,s2,...> | history <dir>"),
    }
    Ok(())
}

fn fmt_dur(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn print_video(v: &ok_core::vod::Video) {
    println!(
        "{}  {:>8}  {:>8}v  {}{}  {} | {}",
        v.id,
        fmt_dur(v.length_seconds),
        v.views,
        v.published_at.get(..10).unwrap_or(&v.published_at),
        if v.recording { " REC" } else { "" },
        v.game,
        v.title.chars().take(50).collect::<String>()
    );
}

fn cmd_channel(a: &Agent, slug: &str) -> Result<()> {
    let i = ok_core::browse::channel(a, slug)?;
    println!("{} ({}) id={} followers={} chatroom={:?}", i.display_name, i.login, i.id, i.followers, i.chatroom_id);
    match &i.live {
        Some(l) => println!("LIVE {:>7}  {} | {}", l.viewers, l.game, l.title),
        None => println!("offline"),
    }
    let page = ok_core::vod::channel_videos(a, slug, &i.display_name)?;
    if let Some(l) = &page.latest {
        print!("latest ");
        print_video(l);
    }
    for shelf in &page.shelves {
        println!("# {} ({})", shelf.title, shelf.items.len());
        for item in shelf.items.iter().take(5) {
            match item {
                ok_core::vod::ShelfItem::Video(v) => print_video(v),
                ok_core::vod::ShelfItem::Clip(c) => println!("{}  {:>3}s  {:>8}v  by:{:<18} | {}", c.slug, c.duration_seconds, c.views, c.curator_name, c.title.chars().take(50).collect::<String>()),
            }
        }
    }
    if let Some(u) = ok_core::vod::live_info(a, slug)? {
        println!("live line: {} viewers, since {}, {} | recording={:?}", u.viewers, u.started_at, u.game, u.archive.map(|r| r.id));
    }
    Ok(())
}

fn chat_text(m: &ok_core::chatmsg::ChatMessage) -> String {
    use ok_core::chatmsg::Segment;
    m.parts.iter().map(|p| match p {
        Segment::Text(t) | Segment::Link(t) | Segment::Highlight(t) => t.clone(),
        Segment::Emote(e) => format!("<{}>", e.name),
    }).collect()
}

fn cmd_chat(a: &Agent, slug: &str, secs: u64, poll_only: bool) -> Result<()> {
    use ok_core::centrifugo::{self, Event};
    let ch = ok_core::kick::channel(a, slug)?.context("no such channel")?;
    let room = ch.chatroom_id.context("no chatroom")?;
    let stop = std::sync::atomic::AtomicBool::new(false);
    let t0 = std::time::Instant::now();
    let mut n = 0;
    let mut on = |e: Event| {
        match e {
            Event::Message(m) => {
                n += 1;
                let badges: Vec<&str> = m.badges.iter().map(|b| b.set_id.as_str()).collect();
                println!("{} [{}] {}: {}", m.color, badges.join(","), m.shown_name, chat_text(&m));
            }
            other => println!("-- {other:?}"),
        }
        t0.elapsed().as_secs() < secs
    };
    if poll_only {
        // The plan B alone: the newest messages every POLL_MS.
        let mut seen = std::collections::HashSet::new();
        while t0.elapsed().as_secs() < secs {
            for m in centrifugo::recent_fresh(a, ch.id)? {
                if seen.insert(m.id.clone()) && !on(Event::Message(m)) {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(centrifugo::POLL_MS));
        }
    } else {
        centrifugo::run(a, room, ch.id, &stop, &mut on);
    }
    println!("{n} messages in {}s", t0.elapsed().as_secs());
    Ok(())
}

fn cmd_favorites(a: &Agent, raw: &str) -> Result<()> {
    let logins: Vec<String> = raw.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    anyhow::ensure!(!logins.is_empty(), "favorites <slug1,slug2,...>");
    let favs = ok_core::favorites::resolve_logins(a, &logins)?;
    let states = ok_core::favorites::fetch_feed(a, &favs)?;
    for shelf in ok_core::favorites::favorite_shelves(&favs, &states) {
        println!("# {} ({})", shelf.title, shelf.items.len());
        for item in &shelf.items {
            match item {
                ok_core::favorites::FeedItem::Stream(s) => {
                    let game = s.game.as_ref().map(|g| g.display_name.as_str()).unwrap_or("");
                    println!("{:20} LIVE {:>7}v  {:24} | {}", s.channel.login, s.viewers, game, s.title.chars().take(55).collect::<String>());
                }
                ok_core::favorites::FeedItem::Channel(c) => {
                    let status = if c.live { "LIVE" } else { "offline" };
                    let game = c.last_game.as_ref().map(|g| g.display_name.as_str()).unwrap_or("");
                    let last = c.last_live.as_deref().map(|t| t.get(..10).unwrap_or(t)).unwrap_or("");
                    println!("{:20} {:7}  {:10}  {}", c.channel.login, status, last, game);
                }
                ok_core::favorites::FeedItem::Video(v) => print_video(v),
            }
        }
    }
    let mut latest_feed = ok_core::favorites::LatestFeed::new();
    latest_feed.seed(&favs, &states);
    let latest = latest_feed.latest();
    println!("# Latest Broadcasts ({}{})", latest.videos.len(), if latest.more { "+" } else { "" });
    for v in latest.videos.iter().take(10) {
        print_video(v);
    }
    Ok(())
}

fn cmd_history(dir: &str) -> Result<()> {
    let hist = ok_core::history::WatchHistory::load(std::path::Path::new(dir));
    println!("# Watch History ({})", hist.len());
    for w in hist.items() {
        if let Some(v) = &w.video {
            print!("at={}  vod   {:18} ", w.at, w.channel.login);
            print_video(v);
        } else {
            let rec = w.recording.as_ref().map(|r| format!(" rec={}", r.id)).unwrap_or_default();
            println!("at={}  live  {:18} ({}){rec}", w.at, w.channel.login, w.channel.display_name);
        }
    }
    Ok(())
}
