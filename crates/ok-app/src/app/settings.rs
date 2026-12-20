// Copied from octane-twitch crates/ot-app/src/app/settings.rs @707dd4c
//! Settings (bolli account/settings.ts): its rows' keys, texts and page, signing in and out.

use super::*;

impl App {
    pub(super) fn signed_in(&mut self, token: String, login: String, catalog: &Catalog) {
        self.auth_token = Some(token.clone());
        self.proxy_auth = Some(Some(token.clone()));
        catalog.ask(Ask::SetToken(Some(token)));
        self.account = Some(login);
        self.following_refresh.change_account();
        self.following = Rows::default();
        self.signin = None;
        self.sign_code = None;
        self.sign_url = None;
        self.go(0, catalog);
        self.save_sign_in();
    }

    /// Opens the Sign In page (from the gate, the chat button or Settings) and starts the Kick sign-in.
    pub(super) fn begin_signin(&mut self, player: &mut Player) {
        self.close_pip(player, None);
        player.stop();
        self.playing = None;
        self.gating = Gating::Open;
        self.screen = Screen::SignIn;
        self.sign_code = None;
        self.sign_error = None;
        self.sign_url = None;
        self.signin = Some(signin::SignIn::start(&self.data_dir));
    }

    /// Sign-in without a phone: opens the Kick sign-in address in the TV's own browser.
    pub(super) fn open_signin_browser(&mut self) {
        let Some(url) = self.sign_url.clone() else { return };
        let p = serde_json::json!({ "id": "com.webos.app.browser", "params": { "target": url } }).to_string();
        match crate::luna::Luna::helper_call("luna://com.webos.applicationManager/launch", &p, crate::player::TAG_OTHER, false) {
            Ok(()) => crate::log("sign-in: opened the TV browser"),
            Err(e) => crate::log(&format!("sign-in: could not open the TV browser: {e:#}")),
        }
    }

    /// Applies `prefs.language` (resolved against the TV's `sys_lang`) to the global translation catalog.
    pub fn apply_lang(&mut self) {
        i18n::set(self.prefs.language.resolve(self.sys_lang));
    }

    pub(super) fn save_sign_in(&mut self) {
        let Some((token, login)) = self.auth_token.as_deref().zip(self.account.as_deref()) else { return };
        if let Err(e) = ok_core::profile::save(&self.data_dir, token, login) {
            crate::log(&format!("saving sign-in failed: {:?}", e.kind()));
            self.show_prompt(
                tr("Couldn't save your sign-in"),
                tr("You're signed in for this session. Try saving again to keep your profile when Octane restarts."),
                vec![(tr("Try again").into(), Act::SaveSignIn), (tr("Continue for now").into(), Act::Home)],
            );
        }
    }

    pub(super) fn sign_out(&mut self, catalog: &Catalog) {
        if let Err(e) = ok_core::profile::clear(&self.data_dir) {
            crate::log(&format!("removing saved sign-in failed: {:?}", e.kind()));
            self.toast(tr("Signed out for this session. Octane couldn't remove the saved sign-in."));
        }
        ok_core::auth::Tokens::clear(&self.data_dir);
        catalog.ask(Ask::SetToken(None));
        self.proxy_auth = Some(None);
        self.auth_token = None;
        self.account = None;
        self.following_refresh.change_account();
        self.following = Rows::default();
        self.go(0, catalog);
    }

    /// A Settings row's Left/Right (value before/after) or OK (bolli settings.ts).
    pub(super) fn setting(&mut self, s: Set, k: Key, catalog: &Catalog) {
        let flip = matches!(k, Key::Left | Key::Right | Key::Ok);
        match s {
            Set::Account if k == Key::Ok && self.account.is_some() => {
                self.prof_focus = 0;
                self.in_menu = false;
                self.screen = Screen::Profile;
                return;
            }
            Set::StartPage => {
                // (signed out, Following is not among the choices: it is not in the menu either)
                let starts: Vec<StartPage> = STARTS.iter().copied().filter(|p| *p != StartPage::Following || self.account.is_some()).collect();
                let i = starts.iter().position(|p| *p == self.prefs.start_page).unwrap_or(0) as isize;
                let d = if k == Key::Left { -1 } else { 1 };
                self.prefs.start_page = starts[(i + d).rem_euclid(starts.len() as isize) as usize];
            }
            Set::Accent if matches!(k, Key::Left | Key::Right) => self.prefs.step_accent(if k == Key::Left { -1 } else { 1 }),
            Set::Language if flip => {
                self.prefs.language = self.prefs.language.step(if k == Key::Left { -1 } else { 1 });
                self.apply_lang();
            }
            Set::ButtonStyle if flip => {
                self.prefs.button_style = self.prefs.button_style.step(if k == Key::Left { -1 } else { 1 });
                self.tab_w_frozen = None;
            }
            Set::Quality if k == Key::Ok => {
                self.prefs.remembered_quality = None;
                self.qpick = None;
            }
            Set::Mature if flip => self.prefs.mature_warning = !self.prefs.mature_warning,
            Set::StartDim if flip => self.prefs.start_dim = !self.prefs.start_dim,
            Set::KeepPreview if flip => self.prefs.keep_preview = !self.prefs.keep_preview,
            Set::PipOnBack if flip && crate::plane::available() => self.prefs.pip_on_back = !self.prefs.pip_on_back,
            Set::Chat if k == Key::Ok => {
                self.chatset_back = Screen::Settings;
                self.chatset = Some(crate::chatset::ChatSettings::open());
                self.screen = Screen::ChatSettings;
                return;
            }
            Set::WatchHistory => {
                self.prefs.history_mode = self.prefs.history_mode.step(if k == Key::Left { -1 } else { 1 });
                // (History's item comes or goes before Settings': focus stays on Settings)
                self.menu = self.menu_items().len();
                self.rebuild_favorites();
            }
            Set::ClearHistory if k == Key::Ok => {
                if self.history.is_empty() {
                    return;
                }
                // bolli settings.ts: the confirm box's words.
                self.show_prompt(
                    tr("Clear Watch History?"),
                    tr("Everything you watched is taken out of History. Past broadcasts still resume where you stopped."),
                    vec![(tr("No, cancel").into(), Act::ToSettings), (tr("Yes, clear").into(), Act::ClearHistory)],
                );
                return;
            }
            Set::LiveRow if flip => {
                self.prefs.favorites_live_row = !self.prefs.favorites_live_row;
                self.rebuild_favorites();
            }
            Set::AllRow if flip => {
                self.prefs.favorites_all_row = !self.prefs.favorites_all_row;
                self.rebuild_favorites();
            }
            Set::Updates if k == Key::Ok => {
                self.update_ok(catalog);
                return;
            }
            Set::Version if k == Key::Ok => {
                self.open_this_news();
                return;
            }
            _ => return,
        }
        let _ = self.prefs.save(&self.data_dir);
    }

    pub(super) fn setting_text(&self, s: Set) -> (&'static str, String, String) {
        let on = |b: bool| if b { tr("On").to_string() } else { tr("Off").to_string() };
        match s {
            Set::StartPage => {
                let raw = match self.prefs.start_page {
                    StartPage::History => "History",
                    StartPage::Favorites => "Favorites",
                    StartPage::Following => "Following",
                    StartPage::Browse => "Browse",
                    StartPage::Search => "Search",
                    _ => "Home",
                };
                let name = tr(raw);
                let desc = match raw {
                    "Home" => tr("The app opens on Home.").into(),
                    "Following" => trf("The app opens on {0} (on Home when signed out).", &[name]),
                    "History" => trf("The app opens on {0} (on Home unless Watch History has its own page).", &[name]),
                    _ => trf("The app opens on {0}.", &[name]),
                };
                (tr("Start Page"), name.into(), desc)
            }
            // Stremio Origin settings.c lookS "accent".
            Set::Accent => {
                let (key, raw_name) = crate::prefs::ACCENTS[self.prefs.accent_index()];
                let name = tr(raw_name);
                (tr("Accent Color"), name.into(), if key == "dynamic" {
                    tr("Dynamic: the colors of the channel or game in focus.").into()
                } else {
                    trf("Every screen keeps {0}, whatever is in focus.", &[name])
                })
            }
            Set::Language => {
                let val = match self.prefs.language {
                    Language::System => trf("System ({0})", &[self.sys_lang.native_name()]),
                    Language::English => Lang::En.native_name().into(),
                    Language::Spanish => Lang::EsEs.native_name().into(),
                    Language::Russian => Lang::Ru.native_name().into(),
                    Language::French => Lang::Fr.native_name().into(),
                };
                (tr("Language"), val, tr("The language of the app's texts. System follows the TV.").into())
            }
            Set::ButtonStyle => match self.prefs.button_style {
                ButtonStyle::Icons => (
                    tr("Button Style"),
                    tr("Icons").into(),
                    tr("Buttons and top tabs show icons; focused buttons show their name.").into(),
                ),
                ButtonStyle::Text => (
                    tr("Button Style"),
                    tr("Text").into(),
                    tr("Buttons and top tabs show text labels.").into(),
                ),
            },
            Set::Account => match &self.account {
                Some(a) => (tr("Your Profile"), a.clone(), trf("Signed in as {0}", &[a])),
                None => (tr("Sign In"), String::new(), tr("Sign in to chat").into()),
            },
            Set::Quality => match self.prefs.remembered_quality {
                None => (tr("Remembered Quality"), tr("Auto").into(), tr("New streams start at Auto: no quality is remembered.").into()),
                Some(q) => {
                    let h = q.height.to_string();
                    (tr("Remembered Quality"), format!("{h}p"), trf("New streams start at {0}p. OK forgets it: they start at Auto.", &[&h]))
                }
            },
            // bolli settings.ts GATE.
            Set::Mature => (tr("Mature Content Warning"), on(self.prefs.mature_warning), if self.prefs.mature_warning {
                tr("Mature content asks \"Just one second...\" first, once per channel.").into()
            } else {
                tr("Mature content plays at once, without a warning.").into()
            }),
            // bolli settings.ts DIM.
            Set::StartDim => (tr("Start Dim"), on(self.prefs.start_dim), if self.prefs.start_dim {
                tr("A player opens with its info over a dimmed picture for a moment.").into()
            } else {
                // (bolli's line goes on "keys act at once": here, as ever with the info hidden, a key shows it first)
                tr("A player opens on a clear picture; the first key shows its info.").into()
            }),
            // bolli settings.ts PREVIEW.
            Set::KeepPreview => (tr("Keep Preview on Channel Page"), on(self.prefs.keep_preview), if self.prefs.keep_preview {
                tr("On a channel's page, its live preview stays in view beside the header while you browse its videos.").into()
            } else {
                tr("On a channel's page, the header covers its live preview while you browse its videos.").into()
            }),
            Set::PipOnBack => {
                if !crate::plane::available() {
                    (tr("PiP on Back"), tr("Off").into(), tr("This TV has no Picture-in-Picture (it needs webOS 5 or later).").into())
                } else if self.prefs.pip_on_back {
                    (tr("PiP on Back"), tr("On").into(), tr("Back in a player shrinks it into the mini-player; Go Back on screen still leaves it.").into())
                } else {
                    (tr("PiP on Back"), tr("Off").into(), tr("Back in a player leaves it.").into())
                }
            }
            Set::Chat => (tr("Live Chat"), String::new(), crate::chatset::summary(&self.prefs)),
            // bolli settings.ts HISTORY, CLEAR, LIVE_ROW, ALL_ROW (docs/SETTINGS.md).
            Set::WatchHistory => match self.prefs.history_mode {
                HistoryMode::Favorites => (tr("Watch History"), tr("In Favorites").into(), tr("What you watched, in a Continue Watching row at the top of Favorites. Kept only on this TV.").into()),
                HistoryMode::Page => (tr("Watch History"), tr("Own Page").into(), tr("What you watched, on a History page in the menu, after Home. Kept only on this TV.").into()),
                HistoryMode::Off => (tr("Watch History"), tr("Off").into(), tr("Not shown, but still kept on this TV: it is all there when you show it again.").into()),
            },
            Set::ClearHistory => (tr("Clear History"), String::new(), if self.history.is_empty() {
                tr("Watch History is empty.").into()
            } else {
                let n = self.history.len();
                let ns = n.to_string();
                trn(
                    "Takes everything out of Watch History ({0} item). OK asks first.",
                    "Takes everything out of Watch History ({0} items). OK asks first.",
                    n as u64,
                    &[&ns],
                )
            }),
            Set::LiveRow => (tr("Live Now Row"), on(self.prefs.favorites_live_row), if self.prefs.favorites_live_row {
                tr("Favorites shows the favorites that are live in a row of their own.").into()
            } else {
                tr("Favorites leaves the Live Now row out.").into()
            }),
            Set::AllRow => (tr("All Favorites Row"), on(self.prefs.favorites_all_row), if self.prefs.favorites_all_row {
                tr("Favorites shows every favorite in a row, live or not.").into()
            } else {
                tr("Favorites leaves the All Favorites row out; hold OK on a broadcast to manage its channel.").into()
            }),
            Set::Updates => self.update_text(),
            Set::Version => (
                tr("Version"),
                if cfg!(feature = "debug-log") {
                    format!("{} (debug)", env!("CARGO_PKG_VERSION"))
                } else {
                    env!("CARGO_PKG_VERSION").into()
                },
                tr("Octane for Kick, a native Kick client for LG TVs. OK shows what's new.").into(),
            ),
        }
    }

    pub(super) fn draw_settings(&mut self, g: &mut Gfx, t: &mut Text) {
        let acc = self.accent.cur;
        let btex = self.glass_bg.tex_id();
        self.orbs.draw(g, 0.95, &acc);
        t.draw(g, tr("Settings"), LEFT, 150.0, 52, Weight::Bold, TEXT);
        let (rh, top) = (104.0, 240.0);
        let scroll = (self.set_focus as f32 - 5.0).max(0.0) * rh;
        for (i, s) in SETTINGS.iter().enumerate() {
            let y = top + i as f32 * rh - scroll;
            if y < 200.0 {
                continue;
            }
            let (title, value, line) = self.setting_text(*s);
            let focused = !self.in_menu && self.set_focus == i;
            let w = 1300.0;
            self.hit(LEFT, y, w, rh - 14.0, Hit::Setting(i));
            if focused {
                glass::lglass_accent(g, LEFT, y, w, rh - 14.0, 22.0, 0.96, &acc);
            } else {
                glass::lglass_liquid(g, btex, LEFT, y, w, rh - 14.0, 22.0, 0.9, 0.25, (i % 4) as i32, self.time_s, &acc);
            }
            let fg = if focused { acc.fg } else { TEXT };
            t.draw(g, title, LEFT + 32.0, y + 12.0, 28, Weight::Bold, fg);
            let line = t.fit(&line, 22, Weight::Regular, w - 360.0);
            t.draw(g, &line, LEFT + 32.0, y + 52.0, 22, Weight::Regular, if focused { fg } else { MUTED });
            if !value.is_empty() {
                let v = if matches!(s, Set::Version | Set::Updates) { value } else { format!("‹  {value}  ›") };
                let vw = t.measure(&v, 26, Weight::Bold);
                t.draw(g, &v, LEFT + w - 32.0 - vw, y + 28.0, 26, Weight::Bold, fg);
                if matches!(s, Set::Accent) {
                    // the colour itself beside its name (Stremio Origin draws its swatches)
                    let (cx, cy) = (LEFT + w - 32.0 - vw - 26.0, y + 45.0);
                    g.circle(cx, cy, 13.0, 0xffff_ffff);
                    g.circle(cx, cy, 11.0, acc.acc);
                }
            }
        }
        self.draw_menu(g, t);
    }
}
