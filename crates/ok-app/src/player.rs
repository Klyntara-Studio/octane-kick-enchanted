// Copied from octane-twitch crates/ot-app/src/player.rs @707dd4c
//! Live playback for the UI: the stream's own HLS address into the TV's own HLS player (com.webos.media,
//! the default engine). `play(login)` / `stop()`; `tick()` drains the media service's replies.
//! Kick changes: no local proxy (Kick's HLS plays as-is, notes/PLAN.md Fase 0). The live address comes from
//! `ok_core::livesrc::LiveSource` (resolved on a worker thread, a fresh one on every start or reload) and is
//! loaded like a video's; ad-break state is gone.
//! Past broadcasts and clips go straight to the same player (`play_url`: Twitch's VOD playlists carry no ads),
//! with the position, length, seek and end the way Stremio Origin reads them (video_webos.c).

use crate::luna::Luna;
use crate::log;
use std::sync::mpsc::Receiver;
use std::time::Instant;
use ok_core::livesrc::LiveSource;

pub(crate) const TAG_OTHER: u64 = 1;
/// The TV's screensaver asking (bolli core/screensaver.ts).
const TAG_SAVER: u64 = 2;
/// The Homebrew Channel's replies, handed to the app (app/update.rs): its configuration, an install's steps.
pub const TAG_HB: u64 = 3;
pub const TAG_UPDATE: u64 = 4;
/// System locale lookup (com.webos.settingsservice/getSystemSettings, localeInfo).
pub const TAG_LOCALE: u64 = 5;
const TAG_LOAD_BIT: u64 = 0x4000_0000;
const TAG_EVENTS_BIT: u64 = 0x8000_0000;
const TAG_SEQ_MASK: u64 = 0x3FFF_FFFF;
const POWER: &str = "luna://com.webos.service.tvpower/power/";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Idle,
    Loading,
    Playing,
    /// The stream ended (usher no longer finds the channel), or the video reached its end.
    Ended,
    /// The video could not play.
    Failed,
}

pub struct Player {
    luna: Luna,
    replies: Receiver<(u64, String)>,
    /// The Homebrew Channel's replies (TAG_HB, TAG_UPDATE), for the app to take.
    pub hb_replies: Vec<(u64, String)>,
    pub live: LiveSource,
    app_id: String,
    window_id: Option<String>,
    media_id: Option<String>,
    load_seq: u32,
    sub_tok: Option<std::ffi::c_ulong>,
    generation: u64,
    load_sent: Option<Instant>,
    pub phase: Phase,
    pub login: String,
    pub video: String,
    pub first_frame_ms: Option<u128>,
    pub buffering: u32,
    pub seen_time: bool,
    pub last_pos_at: Option<Instant>,
    pub last_event_at: Option<Instant>,
    pub live_fatal: Option<String>,
    pub reloads: u32,
    #[cfg(feature = "debug-log")]
    last_clock_log: Option<Instant>,
    /// A video or clip (not the live stream): its address, whether HLS, where it starts.
    vod: Option<(String, bool)>,
    start_at: f64,
    /// What plays is a list that grows (Kick's DVR): the TV opens it at its live end, so even 0 s is sought.
    pub growing: bool,
    /// Position and length (s) as the TV reports them.
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    seek_wait: Option<Instant>,
    pub error: String,
    /// Test hook: the pipeline's own volume at 0.
    pub silent: bool,
    /// A live stream's session is built but the picture waits (Twitch's content gate shows: bolli player.ts
    /// prefetches the session meanwhile); false lets it load.
    pub hold: bool,
    /// Our name with the TV's power service (unique per start: the TV keeps a gone app's registration).
    saver_name: String,
}

impl Player {
    pub fn new(luna: Luna, replies: Receiver<(u64, String)>, live: LiveSource, app_id: &str, window_id: Option<String>) -> Player {
        Player {
            luna,
            hb_replies: Vec::new(),
            replies,
            live,
            app_id: app_id.to_string(),
            window_id,
            media_id: None,
            load_seq: 0,
            sub_tok: None,
            generation: 0,
            load_sent: None,
            phase: Phase::Idle,
            login: String::new(),
            video: String::new(),
            first_frame_ms: None,
            buffering: 0,
            seen_time: false,
            last_pos_at: None,
            last_event_at: None,
            live_fatal: None,
            reloads: 0,
            #[cfg(feature = "debug-log")]
            last_clock_log: None,
            vod: None,
            start_at: 0.0,
            growing: false,
            position: 0.0,
            duration: 0.0,
            paused: false,
            seek_wait: None,
            error: String::new(),
            silent: false,
            hold: false,
            saver_name: String::new(),
        }
    }

    /// Keeps the screensaver away while a picture runs (bolli core/screensaver.ts): LG's screensaver blacks out
    /// everything but a playing video (the chat, the overlay) after a few minutes without a key. Before it comes
    /// the TV asks the apps registered with its power service, and one "no" keeps it away; paused, or with no
    /// video, it comes as usual.
    pub fn keep_screensaver_away(&mut self) {
        // The power service takes it only from the app's own id (Stremio Origin), which SDL's helper library
        // already holds in this process: the request goes through that library.
        self.saver_name = self.app_id.clone();
        let p = format!(r#"{{"subscribe":true,"clientName":"{}"}}"#, self.saver_name);
        if let Err(e) = Luna::helper_call(&format!("{POWER}registerScreenSaverRequest"), &p, TAG_SAVER, true) {
            log(&format!("screensaver: {e}"));
        }
    }

    fn saver_asked(&mut self, payload: &str) {
        let Some(ts) = ok_core::screensaver::active_timestamp(payload) else {
            if payload.contains("\"returnValue\":false") || !payload.contains("\"state\"") {
                log(&format!("screensaver: {}", payload.replace('\n', "")));
            }
            return;
        };
        // Held while a picture is loaded and not paused (a paused one lets it come, as bolli does).
        let watching = matches!(self.phase, Phase::Playing | Phase::Loading) && !self.paused && (self.media_id.is_some() || self.phase == Phase::Loading);
        let p = format!(r#"{{"clientName":"{}","ack":{},"timestamp":{ts}}}"#, self.saver_name, !watching);
        log(&format!("screensaver: asked, {}", if watching { "held (a picture runs)" } else { "let through" }));
        if let Err(e) = Luna::helper_call(&format!("{POWER}responseScreenSaverRequest"), &p, TAG_OTHER, false) {
            log(&format!("screensaver: {e}"));
        }
    }

    pub fn is_vod(&self) -> bool {
        self.vod.is_some()
    }

    pub fn media_id_present(&self) -> bool {
        self.media_id.is_some()
    }

    /// Waiting for the address of a video or clip (asked on the catalog worker): shows Loading.
    pub fn prepare(&mut self, key: &str) {
        self.stop();
        self.login = key.to_string();
        self.phase = Phase::Loading;
        self.first_frame_ms = None;
        self.video.clear();
        self.position = 0.0;
        self.duration = 0.0;
        self.paused = false;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.error.clear();
    }

    /// A past broadcast (HLS) or a clip (an MP4 file), starting at `start` s.
    pub fn play_url(&mut self, url: &str, hls: bool, start: f64) {
        self.unload();
        self.vod = Some((url.to_string(), hls));
        self.start_at = start;
        self.growing = false;
        self.position = start;
        // (another video's length would cut the start's seek: a preview going from one tile to the next)
        self.duration = 0.0;
        self.paused = false;
        self.seek_wait = None;
        self.first_frame_ms = None;
        self.video.clear();
        self.error.clear();
        self.buffering = 0;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.reloads = 0;
        self.phase = Phase::Loading;
        self.load_sent = None;
        log(&format!("player: video ({}) from {start:.0} s", if hls { "hls" } else { "file" }));
        self.load();
    }

    pub fn fail(&mut self, why: &str) {
        self.unload();
        self.error = why.to_string();
        self.phase = Phase::Failed;
    }

    fn next_seq(&mut self) -> u32 {
        self.load_seq = self.load_seq.wrapping_add(1) & (TAG_SEQ_MASK as u32);
        if self.load_seq == 0 {
            self.load_seq = 1;
        }
        self.load_seq
    }

    fn load(&mut self) {
        let seq = self.next_seq();
        self.load_sent = Some(Instant::now());
        #[cfg(feature = "debug-log")]
        let hls_flag;
        let win = self.window_id.as_deref().map(|w| format!(r#","windowId":"{w}""#)).unwrap_or_default();
        let (uri, hls) = match &self.vod {
            Some((u, h)) => (u.clone(), *h),
            None => (self.live.url(), true),
        };
        #[cfg(feature = "debug-log")]
        {
            hls_flag = hls;
            log(&format!("player: load seq={seq} hls={hls_flag}"));
        }
        // As Stremio Origin loads it: the HLS name beside "option" (webOS 5+), none for a file.
        let tr = if hls { r#""mediaTransportType":"HLS","# } else { "" };
        let load = format!(
            r#"{{"uri":{},"type":"media","payload":{{{tr}"option":{{"appId":"{}"{win},"useSeekableRanges":true,"bufferControl":{{"userBufferCtrl":false}}}}}}}}"#,
            serde_json::Value::String(uri),
            self.app_id
        );
        if let Err(e) = self.luna.call("luna://com.webos.media/load", &load, TAG_LOAD_BIT | seq as u64) {
            log(&format!("player: {e:#}"));
            self.error = "This video could not be played.".into();
            self.phase = Phase::Failed;
        }
    }

    fn simple(&self, method: &str) {
        if let Some(mid) = &self.media_id {
            let _ = self.luna.call(&format!("luna://com.webos.media/{method}"), &format!(r#"{{"mediaId":"{mid}"}}"#), TAG_OTHER);
        }
    }

    pub fn pause(&mut self) {
        if !self.paused {
            self.paused = true;
            self.simple("pause");
        }
    }

    pub fn resume(&mut self) {
        if self.paused {
            self.paused = false;
            self.simple("play");
        }
    }

    /// Jumps to `to` s (videos and clips).
    pub fn seek(&mut self, to: f64) {
        let to = if self.duration > 0.0 { to.clamp(0.0, (self.duration - 1.0).max(0.0)) } else { to.max(0.0) };
        self.position = to;
        self.seek_wait = Some(Instant::now());
        if let Some(mid) = &self.media_id {
            let _ = self.luna.call("luna://com.webos.media/seek", &format!(r#"{{"mediaId":"{mid}","position":{}}}"#, (to * 1000.0) as u64), TAG_OTHER);
        } else {
            self.start_at = to;
        }
        self.resume();
    }

    pub fn play(&mut self, login: &str) {
        self.unload();
        self.vod = None;
        self.error.clear();
        self.login = login.to_string();
        self.hold = false;
        self.paused = false;
        self.seek_wait = None;
        self.position = 0.0;
        self.duration = 0.0;
        self.buffering = 0;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.reloads = 0;
        self.phase = Phase::Loading;
        self.first_frame_ms = None;
        self.video.clear();
        self.generation = self.live.switch(login);
        log(&format!("player: play {login}"));
    }

    /// Reloads the live `com.webos.media` pipeline with a freshly resolved address (the master's JWT expires).
    pub fn reload_pipeline(&mut self, why: &str) {
        if self.vod.is_some() {
            return;
        }
        self.reloads += 1;
        log(&format!("player: reloading live pipeline ({why}, reload #{})", self.reloads));
        self.unload();
        self.generation = self.live.switch(&self.login);
        self.phase = Phase::Loading;
        self.first_frame_ms = None;
        self.seen_time = false;
        self.last_pos_at = None;
        self.live_fatal = None;
        self.buffering = 0;
        self.paused = false;
        self.video.clear();
    }

    pub fn stop(&mut self) {
        self.unload();
        if self.vod.take().is_none() {
            self.live.stop();
        }
        self.phase = Phase::Idle;
    }

    fn unload(&mut self) {
        self.next_seq();
        if let Some(mid) = self.media_id.take() {
            let _ = self.luna.call("luna://com.webos.media/unload", &format!(r#"{{"mediaId":"{mid}"}}"#), TAG_OTHER);
        }
        if let Some(tok) = self.sub_tok.take() {
            self.luna.cancel(tok);
        }
    }

    pub fn tick(&mut self) {
        if self.vod.is_none() && matches!(self.phase, Phase::Loading | Phase::Playing) && self.live.offline() {
            log(&format!("player: stream ended: {}", self.login));
            self.unload();
            self.live.stop();
            self.phase = Phase::Ended;
        }
        // The channel's address could not be resolved: the app tells why.
        if self.vod.is_none() && self.phase == Phase::Loading && !self.live.offline() {
            if let Some(e) = self.live.error() {
                log(&format!("player: live failed: {e}"));
                self.error = e;
                self.unload();
                self.live.stop();
                self.phase = Phase::Failed;
                return;
            }
        }
        let gen = self.live.generation();
        if self.vod.is_none() && self.phase == Phase::Loading && !self.hold && gen != self.generation && self.media_id.is_none() {
            self.generation = gen;
            self.load();
        }
        while let Ok((tag, payload)) = self.replies.try_recv() {
            match tag {
                tag if tag & TAG_LOAD_BIT != 0 => {
                    let seq = (tag & TAG_SEQ_MASK) as u32;
                    let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                    match v["mediaId"].as_str() {
                        Some(mid) if seq == self.load_seq && self.phase == Phase::Loading && self.media_id.is_none() => {
                            self.media_id = Some(mid.to_string());
                            self.sub_tok = self.luna.call("luna://com.webos.media/subscribe", &format!(r#"{{"mediaId":"{mid}","subscribe":true}}"#), TAG_EVENTS_BIT | seq as u64).ok();
                            let _ = self.luna.call("luna://com.webos.media/notifyForeground", &format!(r#"{{"connectionId":"{mid}"}}"#), TAG_OTHER);
                            if self.silent {
                                let _ = self.luna.call("luna://com.webos.media/setVolume", &format!(r#"{{"mediaId":"{mid}","volume":0}}"#), TAG_OTHER);
                            }
                            let _ = self.luna.call("luna://com.webos.media/play", &format!(r#"{{"mediaId":"{mid}"}}"#), TAG_OTHER);
                            if self.vod.is_some() && (self.start_at > 1.0 || self.growing) {
                                let at = self.start_at;
                                self.seek(at);
                            }
                        }
                        Some(mid) => {
                            // Left or superseded while it loaded: nobody's pipeline.
                            let _ = self.luna.call("luna://com.webos.media/unload", &format!(r#"{{"mediaId":"{mid}"}}"#), TAG_OTHER);
                        }
                        None => {
                            log(&format!("player: load refused: {}", sanitize_luna_log(&payload)));
                            if seq == self.load_seq && self.phase == Phase::Loading {
                                self.error = "This video could not be played.".into();
                                self.phase = Phase::Failed;
                            }
                        }
                    }
                }
                tag if tag & TAG_EVENTS_BIT != 0 => {
                    let seq = (tag & TAG_SEQ_MASK) as u32;
                    if seq != self.load_seq {
                        continue;
                    }
                    let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                    if v["mediaId"].as_str().is_some_and(|m| Some(m) != self.media_id.as_deref()) {
                        continue;
                    }
                    self.last_event_at = Some(Instant::now());
                    #[cfg(feature = "debug-log")]
                    {
                        let is_clock = (payload.contains("\"currentTime\"")
                            || payload.contains("\"bufferRange\"")
                            || payload.contains("streamingInfo")
                            || payload.contains("subtitlePosition"))
                            && !payload.contains("\"error\"")
                            && !payload.contains("\"errorText\"")
                            && !payload.contains("\"returnValue\":false");
                        let due = !is_clock || self.last_clock_log.is_none_or(|t| t.elapsed().as_secs() >= 10);
                        if due {
                            if is_clock {
                                self.last_clock_log = Some(Instant::now());
                            }
                            let clean: String = sanitize_luna_log(&payload).replace('\n', " ").chars().take(400).collect();
                            log(&format!("ev[{seq}]: {clean}"));
                        }
                    }
                    if let Some(vi) = v.get("videoInfo") {
                        self.video = format!("{}x{}@{}", vi["width"], vi["height"], vi["frameRate"]);
                    }
                    if v.get("playing").is_some() && self.phase == Phase::Loading {
                        self.phase = Phase::Playing;
                        self.first_frame_ms = self.load_sent.map(|t| t.elapsed().as_millis());
                        log(&format!("player: playing after {:?} ms", self.first_frame_ms));
                    }
                    if v.get("bufferingStart").is_some() {
                        self.buffering += 1;
                    }
                    if v.get("error").is_some() {
                        log(&format!("player: event {}", sanitize_luna_log(&payload)));
                    }
                    if self.vod.is_some() {
                        if v["returnValue"] == serde_json::Value::Bool(false) && payload.contains("is not running") && self.phase == Phase::Playing {
                            log(&format!("player: video pipeline stopped: {}", sanitize_luna_log(&payload)));
                        }
                        self.vod_event(&payload);
                    } else {
                        if let Some(ms) = ok_core::watchdog::parse_json_num(&payload, "\"currentTime\":") {
                            let s = ms / 1000.0;
                            if !self.seen_time || (s - self.position).abs() > 0.01 {
                                self.seen_time = true;
                                self.position = s;
                                self.last_pos_at = Some(Instant::now());
                            }
                        }
                        use ok_core::watchdog::{classify_live_event, LiveMediaEvent};
                        match classify_live_event(&payload) {
                            LiveMediaEvent::PipelineDied(msg) | LiveMediaEvent::FatalError(msg) => {
                                let clean = sanitize_luna_log(&msg);
                                log(&format!("player: live error: {clean}"));
                                self.live_fatal = Some(clean);
                            }
                            LiveMediaEvent::Ended => {
                                log("player: live endOfStream");
                                self.live_fatal = Some("endOfStream".into());
                            }
                            LiveMediaEvent::Paused => {
                                log("player: live paused unexpectedly");
                            }
                            _ => {}
                        }
                    }
                }
                TAG_SAVER => self.saver_asked(&payload),
                TAG_HB | TAG_UPDATE | TAG_LOCALE => self.hb_replies.push((tag, payload)),
                _ => {
                    if payload.contains("\"returnValue\":false") && !payload.contains("\"No Error\"") {
                        log(&format!("player: call failed: {}", sanitize_luna_log(&payload)));
                    }
                }
            }
        }
    }
}

impl Player {
    /// A video's clock and end, read as Stremio Origin reads them: the first number after a key
    /// ({"currentTime":{"currentTime":8580}} nests it), in ms.
    fn vod_event(&mut self, p: &str) {
        let waiting = self.seek_wait.is_some_and(|t| t.elapsed().as_secs() < 8);
        if p.contains("seekDone") {
            self.seek_wait = None;
        }
        if let Some(v) = ok_core::watchdog::parse_json_num(p, "\"currentTime\":") {
            if !waiting {
                self.position = v / 1000.0;
            }
        }
        if let Some(d) = ok_core::watchdog::parse_json_num(p, "\"duration\":") {
            if d > 0.0 {
                self.duration = d / 1000.0;
            }
        }
        if p.contains("endOfStream") {
            log("player: video ended");
            self.unload();
            self.phase = Phase::Ended;
        }
        if p.contains("errorText") && !p.contains("\"No Error\"") && self.phase == Phase::Loading {
            log(&format!("player: video error: {}", sanitize_luna_log(p).chars().take(300).collect::<String>()));
            self.error = "This video could not be played.".into();
            self.unload();
            self.phase = Phase::Failed;
        }
    }
}

/// Strips query strings from any HTTP(S) URLs embedded in Luna payloads before logging.
fn sanitize_luna_log(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("http://").or_else(|| rest.find("https://")) {
        out.push_str(&rest[..i]);
        let url_part = &rest[i..];
        let end = url_part.find(|c: char| c.is_whitespace() || matches!(c, '"' | '}' | '\\')).unwrap_or(url_part.len());
        let url = &url_part[..end];
        out.push_str(ok_core::http::strip_query(url));
        rest = &url_part[end..];
    }
    out.push_str(rest);
    out
}
