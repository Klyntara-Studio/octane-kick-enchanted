// Copied from octane-twitch crates/ot-core/src/vodplay.rs @707dd4c
//! VOD playback (Kick's signed VOD master, asked by the video's uuid) and clip playback (the clip's HLS master), plus
//! pure resume-position and seek-track logic, ported from bolli-twitch's `views/player/resume.ts` and
//! `views/player/track.ts`.
//!
//! Signed URLs (the VOD master's `init=`) are never logged or printed.

use crate::http::{self, Agent};
use crate::kick;
use serde::{Deserialize, Serialize};

/// Default max height on webOS.
pub const DEFAULT_MAX_HEIGHT: u32 = 1080;

/// Resume constants from bolli `views/player/resume.ts`.
pub const RESUME_KEPT: usize = 100;
/// Within this many seconds of the end, a VOD counts as watched and is forgotten.
pub const RESUME_END_S: f64 = 30.0;
/// Positions earlier than this many seconds are not worth keeping.
pub const RESUME_MIN_S: f64 = 10.0;

/// Seek-track constants from bolli `views/player/track.ts`.
pub const SEEK_STEP_S: f64 = 10.0;
pub const SEEK_HELD_GAP_MS: u64 = 300;
pub const SEEK_SPEED_UP_MS: u64 = 400;
pub const SEEK_DOUBLE_MS: u64 = 300;

/// A past broadcast's master playlist: its signed address and its text, and whether it still records (Kick's
/// `video_stream_status: live`: the list grows, an `EVENT` list with an end so far).
pub struct VodMaster {
    pub url: String,
    pub text: String,
    pub recording: bool,
    /// While it still records: Kick's DVR master (signed), whose lists grow by themselves (`EVENT`, no end), so a
    /// player never reaches an end it must reload from; empty otherwise.
    pub dvr: String,
}

impl std::fmt::Debug for VodMaster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VodMaster").field("url", &http::strip_query(&self.url)).field("recording", &self.recording).finish()
    }
}

/// A video's master (by its uuid): Kick's playback answer, then the master itself. A refusal comes with what it
/// means for the player (bolli `classify`). Never logged (it is signed).
pub fn vod_master(agent: &Agent, uuid: &str) -> Result<VodMaster, (anyhow::Error, crate::gate::Failure)> {
    use crate::gate::classify_error;
    let p = kick::vod_playback(agent, uuid).map_err(|e| {
        let f = classify_error(&e, false);
        (e, f)
    })?;
    let text = http::get_text(agent, &p.vod).map_err(|e| {
        let f = classify_error(&e, false);
        (e, f)
    })?;
    let recording = p.status == "live";
    Ok(VodMaster { recording, dvr: if recording { p.dvr } else { String::new() }, url: p.vod, text })
}

/// Quality name as Twitch's quality menu displays it: fps only above 30 (`player/master.ts` `qualityName`).
pub fn quality_name(height: u32, fps: u32) -> String {
    if fps > 30 {
        format!("{height}p{fps}")
    } else {
        format!("{height}p")
    }
}

// ---------------------------------------------------------------------------
// Resume logic — pure data & functions ported from `views/player/resume.ts`
// ---------------------------------------------------------------------------

/// One kept VOD resume position, stored newest first (bolli `views/player/resume.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeEntry {
    pub id: String,
    pub seconds: u64,
}

/// Where the viewer stopped in `id` on this device (`0` if not kept).
pub fn resume_at(entries: &[ResumeEntry], id: &str) -> u64 {
    entries.iter().find(|e| e.id == id).map(|e| e.seconds).unwrap_or(0)
}

/// Where a past broadcast opens: local saved position if any, else Twitch's `viewingHistory.position`,
/// else `0` (bolli `resume.ts` `startOf`).
pub fn start_of(entries: &[ResumeEntry], id: &str, twitch_position: Option<u64>) -> u64 {
    let local = resume_at(entries, id);
    if local > 0 {
        local
    } else {
        twitch_position.unwrap_or(0)
    }
}

/// Fraction of a VOD watched (`0.0..1.0`); `0.0` if not started or already within `RESUME_END_S`
/// of the end (bolli `resume.ts` `watchedPart`).
pub fn watched_part(entries: &[ResumeEntry], id: &str, twitch_position: Option<u64>, length_seconds: u64) -> f64 {
    let pos = start_of(entries, id, twitch_position) as f64;
    let len = length_seconds as f64;
    if len > 0.0 && pos > 0.0 && pos < len - RESUME_END_S {
        pos / len
    } else {
        0.0
    }
}

/// Pure update of the kept resume list when the viewer is at `seconds` of a video of `length`
/// seconds (`length <= 0.0` means unknown length) — bolli `resume.ts` `keepPosition`.
///
/// - Below `RESUME_MIN_S` (10 s): not kept (removes any older entry for `id`).
/// - Within `RESUME_END_S` (30 s) of `length`: counts as watched and is forgotten.
/// - Otherwise: stored at the front with `seconds.floor() as u64`, list capped at `RESUME_KEPT` (100).
pub fn keep_position(entries: &[ResumeEntry], id: &str, seconds: f64, length: f64) -> Vec<ResumeEntry> {
    let mut next: Vec<ResumeEntry> = entries.iter().filter(|e| e.id != id).cloned().collect();
    let done = length > 0.0 && seconds >= length - RESUME_END_S;
    let keeps = seconds >= RESUME_MIN_S && !done;
    if keeps {
        next.insert(0, ResumeEntry { id: id.to_string(), seconds: seconds.floor() as u64 });
    }
    next.truncate(RESUME_KEPT);
    next
}

// ---------------------------------------------------------------------------
// Seek acceleration — pure state ported from `views/player/track.ts`
// ---------------------------------------------------------------------------

/// D-pad Left/Right seeking state for VODs and clips (`views/player/track.ts`).
#[derive(Debug, Clone, Default)]
pub struct SeekTrack {
    pub duration: f64,
    pub pending: Option<f64>,
    last_step_ms: u64,
    held_since_ms: u64,
    held_dir: i8,
}

impl SeekTrack {
    pub fn new(duration: f64) -> Self {
        Self { duration: duration.max(0.0), ..Default::default() }
    }

    /// Processes a Left (`-1`) or Right (`+1`) press at `now_ms` starting from `position` (s).
    /// Returns the new pending target position clamped to `[0, duration]`.
    pub fn step(&mut self, dir: i8, position: f64, now_ms: u64) -> f64 {
        let dir = dir.signum();
        if dir != self.held_dir || now_ms.saturating_sub(self.last_step_ms) > SEEK_HELD_GAP_MS {
            self.held_since_ms = now_ms;
            self.held_dir = dir;
        }
        self.last_step_ms = now_ms;
        let held = now_ms.saturating_sub(self.held_since_ms) as f64;
        let max_step = (3.0 * SEEK_STEP_S).max(self.duration / 20.0);
        let step = if held <= SEEK_SPEED_UP_MS as f64 {
            SEEK_STEP_S
        } else {
            max_step.min(SEEK_STEP_S * 2.0_f64.powf((held - SEEK_SPEED_UP_MS as f64) / SEEK_DOUBLE_MS as f64))
        };
        let from = self.pending.unwrap_or(position);
        let mut to = (from + (dir as f64) * step).max(0.0);
        if self.duration > 0.0 {
            to = to.min(self.duration);
        }
        self.pending = Some(to);
        to
    }

    /// Commits and clears the pending position (returns `None` when none was pending).
    pub fn commit(&mut self) -> Option<f64> {
        self.held_dir = 0;
        self.pending.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_real_kick_vod_master_fixture() {
        let master = include_str!("../tests/fixtures/kick_vod_master.m3u8");
        let variants = crate::hls::parse_master(master, "https://web.kick.com/api/v1/stream/manifest.m3u8?init=x");
        assert_eq!(variants.iter().map(|v| v.height).collect::<Vec<_>>(), [1080, 720, 480, 360, 160], "best first, no I-frame lists");
        assert!(variants.iter().all(|v| v.uri.starts_with("https://") && v.uri.ends_with(".m3u8")));
        assert_eq!(quality_name(variants[0].height, 60), "1080p60");
    }

    #[test]
    fn vod_master_debug_hides_the_signature() {
        let m = VodMaster { url: "https://web.kick.com/api/v1/stream/manifest.m3u8?init=SECRET".into(), text: String::new(), recording: true, dvr: "https://stream.kick.com/dvr?token=SECRET".into() };
        let s = format!("{m:?}");
        assert!(!s.contains("SECRET") && s.contains("manifest.m3u8"), "{s}");
    }

    #[test]
    fn resume_thresholds_ordering_and_cap() {
        let mut list: Vec<ResumeEntry> = Vec::new();
        // Below MIN_S (10s): not saved.
        list = keep_position(&list, "v1", 9.9, 3600.0);
        assert!(list.is_empty());
        assert_eq!(resume_at(&list, "v1"), 0);

        // At MIN_S: saved, floored.
        list = keep_position(&list, "v1", 10.7, 3600.0);
        assert_eq!(resume_at(&list, "v1"), 10);

        // Updating moves to front.
        list = keep_position(&list, "v2", 120.4, 3600.0);
        list = keep_position(&list, "v1", 500.9, 3600.0);
        assert_eq!(list[0], ResumeEntry { id: "v1".into(), seconds: 500 });
        assert_eq!(list[1], ResumeEntry { id: "v2".into(), seconds: 120 });

        // start_of prefers local over Twitch viewingHistory; falls back to Twitch when not local.
        assert_eq!(start_of(&list, "v1", Some(200)), 500);
        assert_eq!(start_of(&list, "v3", Some(200)), 200);
        assert_eq!(start_of(&list, "v3", None), 0);

        // watched_part: normal vs within END_S of end.
        assert!((watched_part(&list, "v1", None, 1000) - 0.5).abs() < 1e-9);
        assert_eq!(watched_part(&list, "v3", Some(975), 1000), 0.0);
        assert_eq!(watched_part(&list, "v3", Some(970), 1000), 0.0);
        assert!(watched_part(&list, "v3", Some(969), 1000) > 0.96);

        // Within END_S (30s) of end: forgotten!
        list = keep_position(&list, "v1", 3570.0, 3600.0);
        assert_eq!(resume_at(&list, "v1"), 0);
        assert_eq!(list.len(), 1);

        // Unknown length (0): still kept if >= MIN_S.
        list = keep_position(&list, "v_live", 45.2, 0.0);
        assert_eq!(resume_at(&list, "v_live"), 45);

        // Cap at RESUME_KEPT (100): oldest dropped.
        let mut big = Vec::new();
        for i in 0..105 {
            big = keep_position(&big, &format!("vid{i}"), 60.0, 3600.0);
        }
        assert_eq!(big.len(), RESUME_KEPT);
        assert_eq!(big[0].id, "vid104");
        assert_eq!(resume_at(&big, "vid0"), 0);
        assert_eq!(resume_at(&big, "vid5"), 60);
    }

    #[test]
    fn seek_track_steps_accelerates_and_clamps() {
        let mut tr = SeekTrack::new(600.0);
        assert_eq!(tr.step(1, 100.0, 1000), 110.0);
        assert_eq!(tr.step(1, 100.0, 1200), 120.0);
        // Held > SPEED_UP_MS (400ms): accelerates past 10s step.
        let after = tr.step(1, 100.0, 1500);
        assert!(after - 120.0 > 10.0, "expected acceleration, got {after}");
        assert_eq!(tr.commit(), Some(after));
        assert_eq!(tr.commit(), None);

        // Clamp to 0 on left.
        assert_eq!(tr.step(-1, 5.0, 3000), 0.0);
        assert_eq!(tr.commit(), Some(0.0));
        // Clamp to duration on right.
        assert_eq!(tr.step(1, 598.0, 4000), 600.0);
    }

}
