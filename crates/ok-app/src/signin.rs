//! Sign In with Kick's official OAuth (see `ok_core::auth`). The Event/SignIn shape of the original screens is kept.
//!
//! The page shows a QR code (phone on the same Wi-Fi) and, for people without a phone, OK opens the same address in
//! the TV's own browser. Either way Kick sends the user to the GitHub Pages bridge, which hands the code to the
//! listener this thread opened on the TV.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use ok_core::auth;

pub enum Event {
    /// What the page shows. `code` is empty for Kick (no typed code: the QR / browser carries everything);
    /// `qr` is the full authorize address, for the QR and for the TV's browser.
    Code { code: String, uri: String, qr: String },
    SignedIn { token: String, login: String },
    Failed(String),
}

pub struct SignIn {
    pub rx: Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl SignIn {
    pub fn start(data_dir: &Path) -> SignIn {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (dir, flag) = (data_dir.to_path_buf(), cancel.clone());
        let spawned = std::thread::Builder::new().name("ok-signin".into()).spawn({
            let tx = tx.clone();
            move || {
                if let Err(e) = run(&dir, &tx, &flag) {
                    crate::log(&format!("sign-in failed: {e:#}"));
                    if !flag.load(Ordering::Relaxed) {
                        let _ = tx.send(Event::Failed(format!("{e:#}")));
                    }
                }
            }
        });
        if spawned.is_err() {
            let _ = tx.send(Event::Failed("could not start the sign-in".into()));
        }
        SignIn { rx, cancel }
    }
}

fn run(dir: &Path, tx: &Sender<Event>, cancel: &AtomicBool) -> anyhow::Result<()> {
    let cfg = auth::AppConfig::load(dir)?;
    let pending = auth::begin(&cfg)?;
    let _ = tx.send(Event::Code { code: String::new(), uri: "id.kick.com".into(), qr: pending.url.clone() });
    let code = auth::wait_for_code(&pending, Duration::from_secs(600), &|| cancel.load(Ordering::Relaxed))?;
    let agent = ok_core::http::agent(concat!("octane-kick/", env!("CARGO_PKG_VERSION")));
    let tokens = auth::exchange_code(&agent, &cfg, &pending, &code)?;
    tokens.save(dir)?;
    // The name is a nicety: a sign-in that works but cannot read its own name is still a sign-in.
    let login = auth::fetch_user(&agent, &tokens.access_token).map(|u| u.1).unwrap_or_else(|_| "Kick".into());
    let _ = tx.send(Event::SignedIn { token: tokens.access_token, login });
    Ok(())
}
