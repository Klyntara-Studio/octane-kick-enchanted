//! The live stream's address for the TV's player, without a local proxy.
//!
//! Octane for Twitch served an ad-free playlist from 127.0.0.1 (`server.rs`, `timeline.rs`, `live.rs`). Kick's
//! HLS plays as-is in `com.webos.media` (tested on the TV on 2026-12-12, notes/PLAN.md), so this only resolves the
//! channel's master on a worker thread, lists its qualities and picks one: the master itself for Auto (the TV's
//! own ABR), else the best variant not above the height chosen. It keeps the shape of the old `Proxy` the app
//! used (`switch`, `generation`, `offline`, `error`, `qualities`, `set_max_height`) so the screens port unchanged.
//!
//! Each `switch` resolves a fresh master: the IVS JWT carries an `exp` (~10 min) that was not enforced when tested,
//! but every (re)start asks again anyway.

use crate::hls::{self, Variant};
use crate::http::{self, Agent};
use crate::vodplay::quality_name;
use std::sync::{Arc, Mutex};

/// A channel's live master playlist (`Ok(None)`: offline). `kick::live_master` in the app.
pub type Resolve = Arc<dyn Fn(&Agent, &str) -> anyhow::Result<Option<String>> + Send + Sync>;

#[derive(Default)]
struct State {
    /// Bumped by every switch and stop: a worker's answer for an older one is dropped.
    epoch: u64,
    /// Bumped when an address is ready: the player loads it.
    generation: u64,
    master: String,
    variants: Vec<Variant>,
    max_height: u32,
    offline: bool,
    error: Option<String>,
}

pub struct LiveSource {
    state: Arc<Mutex<State>>,
    agent: Agent,
    resolve: Resolve,
}

/// The address to load for `max_height`: the master (Auto) when it allows the best variant, else the best
/// variant not above it (or the smallest). Pure: see the tests.
pub fn pick_url(master: &str, variants: &[Variant], max_height: u32) -> String {
    match variants.first() {
        Some(best) if best.height > max_height => hls::pick(variants, max_height).map(|v| v.uri.clone()).unwrap_or_else(|| master.to_string()),
        _ => master.to_string(),
    }
}

impl LiveSource {
    pub fn new(agent: Agent, resolve: Resolve, max_height: u32) -> LiveSource {
        LiveSource { state: Arc::new(Mutex::new(State { max_height, ..State::default() })), agent, resolve }
    }

    /// Starts resolving `login`'s stream; the player loads once `generation` moves past the value returned.
    pub fn switch(&self, login: &str) -> u64 {
        let (epoch, generation) = {
            let mut g = self.state.lock().unwrap();
            g.epoch += 1;
            g.master.clear();
            g.variants.clear();
            g.offline = false;
            g.error = None;
            (g.epoch, g.generation)
        };
        let (state, agent, resolve, login) = (self.state.clone(), self.agent.clone(), self.resolve.clone(), login.to_string());
        std::thread::spawn(move || {
            let got = resolve(&agent, &login).and_then(|m| match m {
                Some(m) => http::get_text(&agent, &m).map(|text| Some((hls::parse_master(&text, &m), m))),
                None => Ok(None),
            });
            let mut g = state.lock().unwrap();
            if g.epoch != epoch {
                return;
            }
            match got {
                Ok(Some((variants, master))) => {
                    g.variants = variants;
                    g.master = master;
                    g.generation += 1;
                }
                Ok(None) => g.offline = true,
                Err(e) => g.error = Some(format!("{e:#}")),
            }
        });
        generation
    }

    pub fn stop(&self) {
        let mut g = self.state.lock().unwrap();
        g.epoch += 1;
        g.master.clear();
        g.variants.clear();
    }

    /// What the player loads now (empty until resolved).
    pub fn url(&self) -> String {
        let g = self.state.lock().unwrap();
        if g.master.is_empty() {
            return String::new();
        }
        pick_url(&g.master, &g.variants, g.max_height)
    }

    pub fn set_max_height(&self, h: u32) {
        self.state.lock().unwrap().max_height = h;
    }

    pub fn max_height(&self) -> u32 {
        self.state.lock().unwrap().max_height
    }

    /// The qualities, best first (name, height), and the name of the one playing ("Auto" for the master).
    pub fn qualities(&self) -> (Vec<(String, u32)>, String) {
        let g = self.state.lock().unwrap();
        let list: Vec<(String, u32)> = g.variants.iter().map(|v| (quality_name(v.height, v.fps.round() as u32), v.height)).collect();
        let now = match g.variants.first() {
            Some(best) if best.height > g.max_height => {
                hls::pick(&g.variants, g.max_height).map(|v| quality_name(v.height, v.fps.round() as u32)).unwrap_or_else(|| "Auto".into())
            }
            _ => "Auto".into(),
        };
        (list, now)
    }

    pub fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    pub fn offline(&self) -> bool {
        self.state.lock().unwrap().offline
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().unwrap().error.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(h: u32, uri: &str) -> Variant {
        Variant { bandwidth: h as u64 * 1000, width: h * 16 / 9, height: h, fps: 30.0, codecs: String::new(), name: format!("{h}p"), uri: uri.into() }
    }

    #[test]
    fn auto_is_the_master_and_a_cap_picks_a_variant() {
        let vs = [v(1080, "a"), v(720, "b"), v(480, "c"), v(160, "d")];
        assert_eq!(pick_url("m", &vs, 1080), "m");
        assert_eq!(pick_url("m", &vs, 2160), "m");
        assert_eq!(pick_url("m", &vs, 720), "b");
        assert_eq!(pick_url("m", &vs, 600), "c");
        assert_eq!(pick_url("m", &vs, 100), "d");
        assert_eq!(pick_url("m", &[], 720), "m");
    }
}
