// Copied from octane-twitch crates/ot-app/src/app/stall.rs @707dd4c
//! Auto stepping down (bolli player/bandwidth.ts lowerTo, native-engine.ts stalled): the TV's own player cannot be
//! measured, so Auto starts at the best quality (bolli's first guess, 12 Mbit/s, fits 1080p60). A playback whose
//! picture stalls twice within a while steps one quality down, and Auto's picks stay there or below for the rest of
//! the app's run (nothing measured would raise them again). Waits right after a load or a seek are the start filling
//! up, not stalls. A quality the viewer picked, and clips, are never stepped down.

use super::*;

/// Two stalls this close together step Auto one quality down.
const STALL_WINDOW: Duration = Duration::from_secs(30);
/// A wait this soon after a load or a seek is the start filling up, not a stall.
const SETTLE: Duration = Duration::from_secs(3);

/// What the stalls of the playback on screen tell.
pub(super) struct Stalls {
    /// The player's stall count last seen.
    seen: u32,
    /// The last load, seek or pause (stalls right after are not counted), the position then, and the last stall.
    settle: Instant,
    pos: f64,
    last: Option<Instant>,
    /// Auto's ceiling for the run (a height; None: the best).
    pub(super) cap: Option<u32>,
    /// Test hook {"stalls":N}: N stalls made up, one every 8 s of settled playback.
    fake: u32,
    /// The account's 1440p was left for a commercial break: when, and whether the guest's playback saw the break.
    pub(super) high_off: Option<Instant>,
    /// When the 1440p came back after a break; a break again soon after: this stream stays at the guest's qualities.
    pub(super) high_stay: bool,
    pub(super) wd: ok_core::watchdog::LiveWatchdog,
}

impl Default for Stalls {
    fn default() -> Self {
        Stalls {
            seen: 0,
            settle: Instant::now(),
            pos: 0.0,
            last: None,
            cap: None,
            fake: 0,
            high_off: None,
            high_stay: false,
            wd: ok_core::watchdog::LiveWatchdog::new(),
        }
    }
}

impl App {
    /// Test hook {"stalls":N}.
    #[cfg(feature = "test-hooks")]
    pub fn fake_stalls(&mut self, n: u32) {
        self.stalls.fake = n;
    }

    /// Every frame: a stall of the playback on screen, and two close together step Auto one quality down.
    pub(super) fn stall_tick(&mut self, player: &mut Player) {
        let st = &mut self.stalls;
        if st.fake > 0 && st.settle.elapsed() >= SETTLE + Duration::from_secs(5) && st.last.is_none_or(|t| t.elapsed() >= Duration::from_secs(8)) {
            st.fake -= 1;
            player.buffering += 1;
        }
        let stalled = player.buffering > st.seen;
        st.seen = player.buffering;
        let playing = (self.screen == Screen::Player || self.pip.is_some()) && player.phase == Phase::Playing && !player.paused && player.first_frame_ms.is_some();
        // (a seek: the position jumps)
        if !playing || (player.position - st.pos).abs() > 3.0 {
            st.settle = Instant::now();
        }
        st.pos = player.position;
        let close = st.last.is_some_and(|t| t.elapsed() < STALL_WINDOW);
        if stalled && playing && st.settle.elapsed() >= SETTLE {
            st.last = Some(Instant::now());
            crate::log(&format!("stall: the picture waits{}", if close { " (twice)" } else { "" }));
            if close && self.qpick.is_none() && self.playing.as_ref().is_some_and(|c| c.kind != Kind::Clip) {
                self.stalls.last = None;
                self.step_down(player);
            }
        }
        if (self.screen == Screen::Player || self.pip.is_some())
            && self.playing.as_ref().is_some_and(|c| c.kind == Kind::Stream)
            && !player.is_vod()
            && self.gating == Gating::Open
        {
            let now_ms = self.t0.elapsed().as_millis() as u64;
            if player.seen_time && player.last_pos_at.is_some() {
                self.stalls.wd.on_time(player.position, now_ms);
            }
            let fatal = player.live_fatal.take();
            let playing_live = player.phase == Phase::Playing && !player.paused;
            match self.stalls.wd.tick(now_ms, playing_live, now_ms /* no proxy: the stream counts as moving (Kick) */, fatal.is_some(), self.qpick.is_none()) {
                ok_core::watchdog::WatchAction::None => {}
                ok_core::watchdog::WatchAction::Reload => {
                    let why = fatal.as_deref().unwrap_or("picture still");
                    player.reload_pipeline(why);
                }
                ok_core::watchdog::WatchAction::StepDownAndReload => {
                    crate::log("stall: stepping down after repeated live freezes");
                    if !self.step_down(player) {
                        let why = fatal.as_deref().unwrap_or("picture still");
                        player.reload_pipeline(why);
                    }
                }
                ok_core::watchdog::WatchAction::GiveUp => {
                    crate::log("stall: live playback failed after repeated reloads");
                    player.fail("Playback stopped responding.");
                }
            }
        }
    }

    /// Auto one quality below the one playing, for the rest of the run.
    fn step_down(&mut self, player: &mut Player) -> bool {
        let live = self.playing.as_ref().is_some_and(|c| c.kind == Kind::Stream);
        let heights: Vec<u32> = if live {
            player.live.qualities().0.iter().map(|q| q.1).collect()
        } else {
            self.vod_q.iter().map(|q| q.1).collect()
        };
        let now = if live {
            let (qs, cur) = player.live.qualities();
            // (the source plays as "chunked": the tallest)
            qs.iter().find(|q| q.0 == cur).map(|q| q.1).unwrap_or_else(|| heights.iter().copied().max().unwrap_or(0))
        } else {
            // (Auto on a past broadcast plays its best, or under the run's ceiling)
            self.vod_q.iter().find(|q| self.stalls.cap.is_none_or(|c| q.1 <= c)).map(|q| q.1).unwrap_or(0)
        };
        let Some(lower) = heights.iter().copied().filter(|h| *h > 0 && *h < now).max() else { return false };
        crate::log(&format!("stall: Auto steps down from {now}p to {lower}p"));
        self.stalls.cap = Some(lower);
        if live {
            player.live.set_max_height(lower);
            let login = player.login.clone();
            player.play(&login);
        } else {
            let url = self.vod_url(player);
            let at = player.position;
            player.play_url(&url, true, at);
        }
        true
    }
}
