// Copied from octane-twitch crates/ot-app/src/signin.rs @707dd4c
//! Sign In (stub). Twitch's device-code flow was removed; Kick's sign-in is not written yet, so the page
//! only reports that it is not available. The Event/SignIn shape is kept so the screens stay in place.

use std::sync::mpsc::{channel, Receiver};

#[allow(dead_code)]
pub enum Event {
    /// A code to show (user code, address, the activate address with the code filled in for the QR).
    Code { code: String, uri: String, qr: String },
    SignedIn { token: String, login: String },
    Failed(String),
}

pub struct SignIn {
    pub rx: Receiver<Event>,
}

impl SignIn {
    pub fn start() -> SignIn {
        let (tx, rx) = channel();
        let _ = tx.send(Event::Failed("Signing in is not available yet.".into()));
        SignIn { rx }
    }
}
