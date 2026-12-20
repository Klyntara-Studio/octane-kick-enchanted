// Copied from octane-twitch crates/ot-core/src/lib.rs @707dd4c
//! Platform-free core of Octane for Kick: everything here builds and is tested on the PC.
//!
//! Kick changes (structure A in notes/PLAN.md): the ad-free live machinery (`server`, `timeline`, `live`),
//! Twitch sign-in and its account features (`auth`, `follow`, `points`), Twitch's IRC chat (`chat`, replaced by Kick's [`centrifugo`]) and the phone
//! download server (`dlserve`, planned for 0.2) are gone: Kick's HLS plays as-is on the TV. Twitch's GQL client
//! (`twitch`, `config`) is gone too: the data comes from Kick's web API ([`kick`]), which `browse`, `vod`, `vodplay`,
//! `favorites` and `history` adapt to the shapes the screens draw.
//!
//! Octane for Kick Enchanted adds [`auth`]: Kick's official OAuth sign-in (PKCE) and chat sending.

pub mod auth;
pub mod browse;
pub mod centrifugo;
pub mod chatlayout;
pub mod chatmsg;
pub mod debugserve;
pub mod emoji;
pub mod emotes;
pub mod favorites;
pub mod gate;
pub mod heldok;
pub mod history;
pub mod hls;
pub mod http;
pub mod i18n;
pub mod kick;
pub mod livesrc;
pub mod prefs;
pub mod profile;
pub mod screensaver;
pub mod update;
pub mod vod;
pub mod vodchat;
pub mod vodplay;
pub mod watchdog;
