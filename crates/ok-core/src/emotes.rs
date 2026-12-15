// Copied from octane-twitch crates/ot-core/src/emotes.rs @707dd4c
//! Third-party emote sets (7TV, BTTV, FFZ) parsed into name -> image URL, and the emote kinds of chat's settings.
//! The Twitch and third-party fetches are gone (Kick's emotes: [`crate::kick::emote_sets`]); the parsers stay for 7TV,
//! which has Kick sets (0.2).

use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Provider {
    SevenTv,
    Bttv,
    Ffz,
}

#[derive(Debug, Clone)]
pub struct Emote {
    pub provider: Provider,
    /// 1x/2x size URL (the TV draws chat at ~28-56 px).
    pub url: String,
    pub animated: bool,
}

pub fn seventv_set(v: &Value, out: &mut HashMap<String, Emote>) {
    for e in v["emotes"].as_array().into_iter().flatten() {
        let (Some(name), Some(id)) = (e["name"].as_str(), e["id"].as_str()) else { continue };
        let animated = e["data"]["animated"].as_bool().unwrap_or(false);
        // 7TV serves webp and avif (animated too); webp is what the TV can decode without a new codec.
        out.insert(name.into(), Emote { provider: Provider::SevenTv, url: format!("https://cdn.7tv.app/emote/{id}/2x.webp"), animated });
    }
}

pub fn bttv_list(v: &Value, out: &mut HashMap<String, Emote>) {
    for e in v.as_array().into_iter().flatten() {
        let (Some(name), Some(id)) = (e["code"].as_str(), e["id"].as_str()) else { continue };
        let animated = e["animated"].as_bool().unwrap_or(false) || e["imageType"].as_str() == Some("gif");
        out.insert(name.into(), Emote { provider: Provider::Bttv, url: format!("https://cdn.betterttv.net/emote/{id}/2x.webp"), animated });
    }
}

pub fn ffz_sets(v: &Value, out: &mut HashMap<String, Emote>) {
    for (_, set) in v["sets"].as_object().into_iter().flatten() {
        for e in set["emoticons"].as_array().into_iter().flatten() {
            let Some(name) = e["name"].as_str() else { continue };
            let animated = e["animated"].is_object();
            let url = e["animated"]["2"].as_str().or(e["urls"]["2"].as_str()).or(e["urls"]["1"].as_str()).unwrap_or_default();
            if !url.is_empty() {
                out.insert(name.into(), Emote { provider: Provider::Ffz, url: url.to_string(), animated });
            }
        }
    }
}

/// An emote's kind for the live chat settings (bolli chat/emote-kinds.ts): Twitch's own (global, Prime, Turbo), the
/// watched channel's (its subscriber and follower emotes), other channels' subscriber emotes, and word emotes (7TV,
/// BetterTTV, FrankerFaceZ).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmoteKind {
    Twitch,
    Channel,
    Other,
    Word,
}

pub fn own_ids(user: &Value) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    for set in user["subscriptionProducts"].as_array().into_iter().flatten().chain(user["channel"]["localEmoteSets"].as_array().into_iter().flatten()) {
        for e in set["emotes"].as_array().into_iter().flatten() {
            if let Some(id) = e["id"].as_str() {
                ids.insert(id.to_string());
            }
        }
    }
    ids
}

/// bolli emote-kinds.ts `GLOBAL_LIKE`: Twitch's global emotes named like a channel's.
const GLOBAL_LIKE: [&str; 10] = ["imGlitch", "pastaThat", "copyThis", "cmonBruh", "twitchRaid", "bleedPurple", "duDudu", "riPepperonis", "mcaT", "panicBasket"];

/// bolli `CHANNEL_NAME` (`^[0-9]*[a-z][a-z0-9]*[A-Z0-9]`): a channel's prefix (small letters and digits), then a
/// capital or a digit.
fn channel_named(name: &str) -> bool {
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i >= b.len() || !b[i].is_ascii_lowercase() {
        return false;
    }
    i += 1;
    // [a-z0-9]* is greedy but may give back: a capital or digit must follow some run of [a-z0-9].
    let start = i;
    while i < b.len() && (b[i].is_ascii_lowercase() || b[i].is_ascii_digit()) {
        i += 1;
    }
    (i < b.len() && b[i].is_ascii_uppercase()) || b[start..i].iter().any(|c| c.is_ascii_digit())
}

/// bolli emote-kinds.ts `twitchKind`: a Twitch emote's kind from its id and name. `own`: the watched channel's own
/// emotes' ids (None: not known, so every emote counts as Twitch's); one changed with channel points (id_XX) by the
/// id it was made from.
pub fn twitch_kind(id: &str, name: &str, own: Option<&std::collections::HashSet<String>>) -> EmoteKind {
    let Some(own) = own else { return EmoteKind::Twitch };
    if own.contains(id) || (id.len() > 3 && id.as_bytes()[id.len() - 3] == b'_' && own.contains(&id[..id.len() - 3])) {
        return EmoteKind::Channel;
    }
    if channel_named(name) && !GLOBAL_LIKE.contains(&name) {
        EmoteKind::Other
    } else {
        EmoteKind::Twitch
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kinds_like_emote_kinds() {
        let own: std::collections::HashSet<String> = ["123", "emotesv2_abc"].iter().map(|s| s.to_string()).collect();
        assert_eq!(twitch_kind("25", "Kappa", Some(&own)), EmoteKind::Twitch);
        assert_eq!(twitch_kind("123", "xqcL", Some(&own)), EmoteKind::Channel);
        assert_eq!(twitch_kind("emotesv2_abc_HF", "xqcL", Some(&own)), EmoteKind::Channel, "channel points modified");
        assert_eq!(twitch_kind("999", "lirikHYPE", Some(&own)), EmoteKind::Other);
        assert_eq!(twitch_kind("998", "pokiW", Some(&own)), EmoteKind::Other);
        assert_eq!(twitch_kind("997", "a1b2", Some(&own)), EmoteKind::Other, "a digit after the prefix");
        assert_eq!(twitch_kind("996", "cmonBruh", Some(&own)), EmoteKind::Twitch);
        assert_eq!(twitch_kind("995", "PogChamp", Some(&own)), EmoteKind::Twitch);
        assert_eq!(twitch_kind("994", "lol", Some(&own)), EmoteKind::Twitch);
        assert_eq!(twitch_kind("999", "lirikHYPE", None), EmoteKind::Twitch, "not known: Twitch's");
        let user = json!({ "subscriptionProducts": [{ "emotes": [{ "id": "1" }, { "id": "2" }] }, null], "channel": { "localEmoteSets": [{ "emotes": [{ "id": "3" }] }] } });
        assert_eq!(own_ids(&user).len(), 3);
    }

    #[test]
    fn third_party_parsers_and_empty_ffz_url() {
        let mut out = HashMap::new();
        seventv_set(&json!({ "emotes": [{ "name": "catJam", "id": "abc", "data": { "animated": true } }] }), &mut out);
        assert_eq!(out["catJam"].url, "https://cdn.7tv.app/emote/abc/2x.webp");
        assert!(out["catJam"].animated);

        bttv_list(&json!([{ "code": "bttvNice", "id": "def", "imageType": "gif" }]), &mut out);
        assert_eq!(out["bttvNice"].url, "https://cdn.betterttv.net/emote/def/2x.webp");
        assert!(out["bttvNice"].animated);

        ffz_sets(&json!({
            "sets": {
                "1": {
                    "emoticons": [
                        { "name": "KEKW", "urls": { "1": "https://ffz/1", "2": "https://ffz/2" } },
                        { "name": "Empty", "urls": {} },
                        { "name": "Anim", "animated": { "2": "https://ffz/anim2" }, "urls": { "2": "https://ffz/still2" } }
                    ]
                }
            }
        }), &mut out);
        assert_eq!(out["KEKW"].url, "https://ffz/2");
        assert!(!out.contains_key("Empty"));
        assert_eq!(out["Anim"].url, "https://ffz/anim2");
        assert!(out["Anim"].animated);
    }
}
