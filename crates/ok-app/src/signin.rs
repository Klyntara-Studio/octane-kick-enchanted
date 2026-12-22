//! Sign In with Kick's official OAuth (see `ok_core::auth`). The Event/SignIn shape of the original screens is kept.
//!
//! The page shows a QR code and the TV's own address on the local network (for a phone that cannot scan). Either way
//! the phone is sent to Kick, then to the GitHub Pages bridge, which hands the code to the listener this thread opened
//! on the TV. Without a phone, `tools/kick-login.py` signs in on a computer and copies the result to the TV.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use ok_core::auth;
use ok_core::i18n::tr;

pub enum Event {
    /// What the page shows. `code` is empty for Kick (no typed code: the QR / address carries everything);
    /// `qr` is the full authorize address, for the QR; `uri` is the TV's own address on the
    /// local network, a page that sends a phone on to the same Kick address (for when the QR code cannot be scanned).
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
                        let _ = tx.send(Event::Failed(friendly(&e).to_string()));
                    }
                }
            }
        });
        if spawned.is_err() {
            let _ = tx.send(Event::Failed(tr("Couldn't sign in. Try again.").to_string()));
        }
        SignIn { rx, cancel }
    }
}

/// What a failed sign-in means, in the person's language (the technical detail goes to the log).
fn friendly(e: &anyhow::Error) -> &'static str {
    use ok_core::auth::Fail;
    match Fail::of(e) {
        Some(Fail::NoApp) => tr("This TV isn't set up for Kick sign-in yet. Add your Kick app as the README explains."),
        Some(Fail::Offline) => tr("Couldn't reach Kick. Check the TV's internet connection."),
        Some(Fail::Refused) => tr("Kick didn't accept the sign-in. Try again."),
        Some(Fail::TimedOut) => tr("The sign-in took too long. Try again."),
        Some(Fail::NoLan) => tr("The TV isn't connected to a network."),
        _ => tr("Couldn't sign in. Try again."),
    }
}

fn run(dir: &Path, tx: &Sender<Event>, cancel: &AtomicBool) -> anyhow::Result<()> {
    let cfg = auth::AppConfig::load(dir)?;
    let pending = auth::begin(&cfg)?;
    let _ = tx.send(Event::Code { code: String::new(), uri: pending.local_url(), qr: pending.url.clone() });
    let code = auth::wait_for_code(&pending, Duration::from_secs(600), &|| cancel.load(Ordering::Relaxed))?;
    let agent = ok_core::http::agent(concat!("octane-kick/", env!("CARGO_PKG_VERSION")));
    let tokens = auth::exchange_code(&agent, &cfg, &pending, &code)?;
    tokens.save(dir)?;
    // The name is a nicety: a sign-in that works but cannot read its own name is still a sign-in.
    let login = auth::fetch_user(&agent, &tokens.access_token).map(|u| u.1).unwrap_or_else(|_| "Kick".into());
    let _ = tx.send(Event::SignedIn { token: tokens.access_token, login });
    Ok(())
}
