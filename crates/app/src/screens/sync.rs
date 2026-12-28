//! Settings › Sync with other devices: connects this TV with others through Kybisis
//! (`crate::sync`), step by step, and shows how the sharing goes. The left side says what to do;
//! the rows on the right do it. Rows that change something are never first: a step can come while
//! the user presses OK.

use super::common::{self, State};
use crate::host::{Confirm, MenuKind, RdArg, RdFx, RdHost, RdMsg, Typing};
use crate::sync;
use crate::ui::{self, icon::Kind as Icon, Row, VList};
use kybisis_client::Step as Connect;
use plx_machine::machine::{Cx, Effects, EntryId, FocusKey, Fx, GroupId, Handled, Machine, NavOp, ScreenEvent};
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::{Painter, Rect};
use std::borrow::Cow;
use std::time::Instant;

const G: GroupId = GroupId(1);
const BASE: u32 = 0x1000_0000;
const ROWS: usize = 6;
const X: f32 = 160.0;
/// The left side.
const W: f32 = 940.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Connect,
    /// There is no other device yet.
    Create,
    Server,
    Code,
    Cancel,
    Close,
    /// The numbers are the same. `true`: add this TV's lists to the shared ones.
    Same(bool),
    Different,
    UseRestored,
    Disconnect,
    Earlier,
    Devices,
    /// Make a recovery sheet.
    Sheet,
    /// Connect with one.
    Recover,
}

/// What the page offers now. Without a server, that is the first thing to enter.
fn acts(v: &sync::View, has_server: bool) -> &'static [Act] {
    match &v.step {
        None if v.asks_restored() => &[Act::Close, Act::UseRestored, Act::Disconnect],
        None if v.is_admin() => &[Act::Close, Act::Connect, Act::Devices, Act::Sheet, Act::Earlier, Act::Disconnect],
        // Only the device that manages the others can add one.
        None if v.is_connected() => &[Act::Close, Act::Devices, Act::Earlier, Act::Disconnect],
        // It was connected before, or tried to.
        None if v.status.is_some() && has_server => &[Act::Connect, Act::Create, Act::Recover, Act::Server, Act::Earlier],
        None if v.status.is_some() => &[Act::Server, Act::Connect, Act::Earlier],
        None if has_server => &[Act::Connect, Act::Create, Act::Recover, Act::Server],
        None => &[Act::Server, Act::Connect],
        // They open a keyboard, which can be left again.
        Some(Connect::Code { .. }) if v.by_sheet => &[Act::Recover, Act::Cancel],
        Some(Connect::Code { code: None, .. }) if asks(v) => &[Act::Code, Act::Cancel, Act::Server],
        Some(Connect::Code { code: None, .. }) => &[Act::Cancel, Act::Code, Act::Server],
        Some(Connect::Code { .. }) => &[Act::Cancel, Act::Code],
        Some(Connect::Confirm { gives: false, count: 1.., .. }) => &[Act::Different, Act::Same(true), Act::Same(false)],
        Some(Connect::Confirm { .. }) => &[Act::Different, Act::Same(true)],
        Some(Connect::Opening | Connect::Checking | Connect::Waiting { .. } | Connect::Copying) => &[Act::Cancel],
        Some(Connect::Restored) => &[Act::Cancel, Act::UseRestored],
        Some(Connect::Done { .. }) => &[Act::Close],
        Some(Connect::Failed { .. }) if v.by_sheet => &[Act::Cancel, Act::Recover],
        Some(Connect::Failed { .. }) => &[Act::Cancel, Act::Connect],
    }
}

/// The server wants its password or a link from the first device.
fn asks(v: &sync::View) -> bool {
    v.step.as_ref().is_some_and(sync::asks)
}

/// Each step has rows of its own, so that the focus starts at the first one: on the same row it
/// would sit on "Same number" for whoever has just typed the other device's.
fn base(v: &sync::View) -> u32 {
    let n = match &v.step {
        None if v.asks_restored() => 10,
        None if v.is_connected() => 11,
        None => 0,
        Some(Connect::Opening) => 1,
        Some(Connect::Code { .. }) => 2,
        Some(Connect::Checking) => 3,
        Some(Connect::Confirm { .. }) => 4,
        Some(Connect::Waiting { .. }) => 5,
        Some(Connect::Copying) => 6,
        Some(Connect::Restored) => 7,
        Some(Connect::Done { .. }) => 8,
        Some(Connect::Failed { .. }) => 9,
    };
    BASE + n * ROWS as u32
}

pub struct SyncScreen {
    list: VList,
    state: State,
}

impl SyncScreen {
    pub fn new(entry: EntryId) -> Self {
        SyncScreen {
            list: VList { entry, group: G, base: BASE, rect: Rect::new(1180.0, 330.0, 640.0, ROWS as f32 * 80.0), row_h: 80.0, text_size: 28 },
            state: State("sync".into()),
        }
    }

    fn acts(cx: &Cx<'_, RdHost>) -> &'static [Act] {
        acts(&cx.views.store.sync, sync::server(&cx.views.store.prefs).is_some())
    }

    fn list(&self, cx: &Cx<'_, RdHost>) -> VList {
        VList { base: base(&cx.views.store.sync), text_size: ui::sz(26), ..self.list }
    }

    fn rows(cx: &Cx<'_, RdHost>) -> Vec<Row> {
        let st = cx.views.store;
        let two_ways = Self::acts(cx).contains(&Act::Same(false));
        Self::acts(cx)
            .iter()
            .map(|a| match a {
                Act::Connect if matches!(st.sync.step, Some(Connect::Failed { .. })) => Row::new("Try again").icon(Icon::Repeat),
                Act::Connect if st.sync.is_connected() => Row::new("Connect another device").icon(Icon::ListPlus),
                Act::Connect => Row::new("Connect to another device").icon(Icon::ListPlus),
                Act::Create => Row::new("This is the first device").icon(Icon::Check),
                Act::Server => Row::new("Server").icon(Icon::Key).value(sync::server(&st.prefs).map_or_else(|| crate::i18n::tr("Not set").to_string(), |s| s.trim_start_matches("https://").to_string())),
                Act::Code if asks(&st.sync) => Row::new("Type the password").icon(Icon::Key),
                Act::Code => Row::new("Type the other device's number").icon(Icon::Key),
                Act::Cancel => Row::new("Cancel"),
                Act::Close => Row::new("Done"),
                Act::Same(true) if two_ways => Row::new("Same number: add my lists").icon(Icon::Check),
                Act::Same(true) => Row::new("Same number: connect").icon(Icon::Check),
                Act::Same(false) => Row::new("Same number: replace my lists").icon(Icon::Check),
                Act::Different => Row::new("Not the same number"),
                Act::UseRestored => Row::new("Go on with this server").icon(Icon::Check),
                Act::Earlier => Row::new("Earlier versions").icon(Icon::Repeat),
                Act::Devices => Row::new("Devices").icon(Icon::List).value(st.sync.devices.len().to_string()),
                Act::Sheet => Row::new("Access code").icon(Icon::Key).value(crate::i18n::tr(if st.sync.has_sheet { "Made" } else { "None" }).to_string()),
                Act::Recover if st.sync.step.is_some() => Row::new("Type the access code").icon(Icon::Key),
                Act::Recover => Row::new("I have an access code").icon(Icon::Key),
                Act::Disconnect => Row::new("Disconnect this TV").icon(Icon::Leave),
            })
            .collect()
    }

    fn run(act: Act, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        match act {
            Act::Connect | Act::Create | Act::Recover if crate::DATA_TEMPORARY.load(std::sync::atomic::Ordering::Relaxed) => {
                fx.push(Fx::App(RdFx::Toast("The TV gives rdtnative no folder that survives a restart, so it cannot stay connected".into())));
            }
            // Trying again means the same as before.
            Act::Connect if cx.views.store.sync.is_first => fx.push(Fx::App(RdFx::SyncStart(true))),
            Act::Connect => fx.push(Fx::App(RdFx::SyncStart(false))),
            Act::Create => fx.push(Fx::App(RdFx::SyncStart(true))),
            Act::Server => fx.push(Fx::Nav(NavOp::Push(RdArg::Type(Typing::SyncServer)))),
            Act::Code if asks(&cx.views.store.sync) => fx.push(Fx::Nav(NavOp::Push(RdArg::Type(Typing::SyncPassword)))),
            Act::Code => fx.push(Fx::Nav(NavOp::Push(RdArg::Type(Typing::SyncCode)))),
            Act::Cancel => fx.push(Fx::App(RdFx::SyncStop)),
            Act::Close if cx.views.store.sync.step.is_some() => fx.push(Fx::App(RdFx::SyncStop)),
            Act::Close => fx.push(Fx::Nav(NavOp::Pop)),
            Act::Same(merge) => fx.push(Fx::App(RdFx::SyncConfirm(merge))),
            Act::Different => fx.push(Fx::App(RdFx::SyncDecline)),
            Act::UseRestored => fx.push(Fx::App(RdFx::SyncUseRestored)),
            Act::Devices => fx.push(Fx::Nav(NavOp::Push(RdArg::Devices))),
            Act::Sheet => fx.push(Fx::Nav(NavOp::Push(RdArg::Sheet))),
            Act::Recover => fx.push(Fx::Nav(NavOp::Push(RdArg::Type(Typing::SyncSheet)))),
            Act::Earlier => fx.push(Fx::Nav(NavOp::Push(RdArg::Earlier))),
            Act::Disconnect => fx.push(Fx::Nav(NavOp::Present(RdArg::Menu(MenuKind::Confirm(Confirm::SyncLeave))))),
        }
    }
}

/// Draws lines from `y` down and returns where the next ones go.
pub(super) fn para(p: Painter, f: &dyn plx_machine::machine::Measure, s: &str, y: f32, size: i32, ink: [f32; 4], bold: bool, max: usize) -> f32 {
    let mut y = y;
    for l in ui::wrap_lines(f, crate::i18n::tr(s), W, size, bold, max) {
        ui::text_raw(p, &l, X, y, size, ink, ui::ALIGN_LEFT, bold);
        y += size as f32 * ui::LH;
    }
    y
}

fn trf(s: &str, with: &str) -> String {
    crate::i18n::tr(s).replace("{}", with)
}

impl Machine<RdHost> for SyncScreen {
    type Ev = ScreenEvent<RdHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) -> Handled {
        if let Some(a) = common::press_commit_as_activate(ev, cx, |_| true) {
            return self.step(&a, cx, fx);
        }
        match ev {
            ScreenEvent::Mount => fx.push(Fx::App(RdFx::SyncShown)),
            // Leaving the page leaves the steps: nobody could answer the question.
            ScreenEvent::Unmount => fx.push(Fx::App(RdFx::SyncStop)),
            ScreenEvent::Async(_, RdMsg::Changed) | ScreenEvent::Uncover => fx.invalidate(plx_machine::present::Provenance::Lifecycle),
            ScreenEvent::Activate(e) => {
                let acts = Self::acts(cx);
                if let Some(a) = self.list(cx).index(*e, acts.len()).map(|i| acts[i]) {
                    Self::run(a, cx, fx);
                }
                return Handled::Yes;
            }
            ScreenEvent::Input(_) => return Handled::No,
            _ => {}
        }
        Handled::Yes
    }
}

impl Focusable<RdHost> for SyncScreen {
    fn groups(&self, cx: &Cx<'_, RdHost>, out: &mut Vec<GroupSpec>) {
        out.push(self.list(cx).spec(Self::acts(cx).len()));
    }
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, RdHost>) -> Option<GroupId> {
        Some(G)
    }
    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, RdHost>) -> Step<u32> {
        self.list(cx).neighbour(key, dir, Self::acts(cx).len())
    }
    fn place(&self, key: &u32, cx: &Cx<'_, RdHost>, _at: At) -> Option<Placed> {
        let n = Self::acts(cx).len();
        self.list(cx).place(*key, n, self.list(cx).focused(cx, n))
    }
    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        if self.list(cx).index(want.elem, Self::acts(cx).len()).is_some() {
            want
        } else {
            self.list(cx).key(0)
        }
    }
    fn seat(&self, _g: GroupId, _from: Placed, cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        self.list(cx).key(0)
    }
}

impl Screen<RdHost> for SyncScreen {
    fn name(&self) -> &'static str {
        "sync"
    }
    fn state(&self) -> &dyn plx_machine::machine::LogicalState {
        &self.state
    }
    fn crumb(&self, _cx: &Cx<'_, RdHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut plx_ui::frame::Budget, _cx: &Cx<'_, RdHost>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, RdHost>) {
        let p = f.painter;
        let cx = f.cx;
        let m = f.measure;
        let st = cx.views.store;
        let v = &st.sync;
        ui::text(p, "Sync with other devices", X, 60.0, ui::sz(48), ui::WHITE, ui::ALIGN_LEFT, true);
        let rows = Self::rows(cx);
        let list = self.list(cx);
        let focus = list.focused(cx, rows.len());
        list.draw(p, m, &rows, focus);
        list.stops(f, rows.len());

        let (big, ls, hs) = (ui::sz(64), ui::sz(28), ui::sz(24));
        let bad = [1.0, 0.55, 0.5, 1.0];
        let y = 170.0;
        let waiting = |what: &str| {
            ui::spinner(p, cx.views.now_ms, X + 40.0, y + 60.0);
            ui::text(p, what, X + 110.0, y + 40.0, ls, ui::WHITE, ui::ALIGN_LEFT, true);
        };
        match &v.step {
            None if v.is_removed() => {
                let y = para(p, m, "This TV was removed", y, ls, ui::accent(), true, 2);
                para(p, m, "Your data stays here, but is no longer shared. To share it again, connect this TV to another device or use an access code.", y + 16.0, ls, ui::WHITE, false, 4);
            }
            None if v.is_connected() => {
                let status = v.status.as_ref();
                let mut y = para(p, m, "Your settings, lists and Reddit logins are shared between these devices:", y, ls, ui::WHITE, true, 2) + 16.0;
                for d in v.devices.iter().take(10) {
                    let mut line = d.name.clone();
                    if d.is_this {
                        line.push_str(&format!(" \u{b7} {}", crate::i18n::tr("this TV")));
                    }
                    if d.is_admin {
                        line.push_str(&format!(" \u{b7} {}", crate::i18n::tr("manages the others")));
                    }
                    ui::text_cut(p, m, &line, X + 30.0, y, W - 30.0, ls, ui::WHITE, ui::ALIGN_LEFT, false);
                    y += ls as f32 * 1.6;
                }
                if let Some(s) = status {
                    let state = if v.asks_restored() {
                        "The server was restored from a backup. It may have older data than your other devices had."
                    } else {
                        sync::state_text(s.state)
                    };
                    y = para(p, m, state, y + 24.0, ls, ui::accent(), true, 3);
                    if s.pending > 0 {
                        y = para(p, m, &trf("Changes the server does not have yet: {}", &s.pending.to_string()), y + 8.0, hs, ui::DIM, false, 2);
                    }
                    if s.is_admin && !v.has_sheet {
                        para(p, m, "Make an access code: without one, the shared data is lost if you lose every connected device.", y + 8.0, hs, ui::DIM, false, 2);
                    } else if !s.is_admin {
                        para(p, m, "To add a device, use the one that manages the others.", y + 8.0, hs, ui::DIM, false, 2);
                    }
                }
            }
            None => {
                let y = para(p, m, "Share your favourites, settings, read posts, API key and Reddit logins with your other TVs. They are encrypted: the server that passes them on cannot read them.", y, ls, ui::WHITE, false, 5);
                let next = if sync::server(&st.prefs).is_some() {
                    "Is another device connected already? Then connect to it, or use an access code if it is not at hand. If not, this is the first device, and the others connect to it later."
                } else {
                    "You need a Kybisis server: your own, or one of somebody you know. Enter its address once on each device."
                };
                let y = para(p, m, next, y + 24.0, hs, ui::DIM, false, 4);
                if let Some(e) = &v.broken {
                    para(p, m, &format!("{} {e}", crate::i18n::tr("The shared data cannot be opened:")), y + 24.0, hs, bad, true, 4);
                }
            }
            Some(Connect::Opening) => waiting("Getting a number\u{2026}"),
            Some(Connect::Checking) if v.is_first => waiting("Setting up\u{2026}"),
            Some(Connect::Checking) if v.by_sheet => waiting("Asking the server\u{2026}"),
            Some(Connect::Checking) => waiting("Looking for the other device\u{2026}"),
            Some(Connect::Copying) => waiting("Copying your data\u{2026}"),
            Some(Connect::Code { code, trouble, is_created, .. }) => {
                let mut y = y;
                if let Some(t) = trouble {
                    y = para(p, m, sync::trouble_text(*t), y, ls, bad, true, 2) + 12.0;
                } else if *is_created {
                    y = para(p, m, "The server is set up. Now connect the other device.", y, ls, ui::accent(), true, 2) + 12.0;
                }
                match code {
                    // Nobody has a number for the first device, or for a sheet.
                    _ if asks(v) || v.by_sheet => {}
                    Some(c) => {
                        y = para(p, m, "On the other device, open the same page and type this number:", y, ls, ui::WHITE, false, 2);
                        ui::text_raw(p, c.digits.as_deref().unwrap_or_default(), X, y + 10.0, big, ui::accent(), ui::ALIGN_LEFT, true);
                        y += big as f32 * 1.5;
                        let left = c.until.saturating_duration_since(Instant::now()).as_secs();
                        y = para(p, m, &trf("A new number comes in {}.", &format!("{}:{:02}", left / 60, left % 60)), y, hs, ui::FAINT, false, 1);
                        para(p, m, "Or type the number that the other device shows.", y + 12.0, hs, ui::DIM, false, 2);
                        ui::animating();
                    }
                    None => {
                        para(p, m, "Type the link that the other device or the server shows. To use numbers, enter the server's address first.", y, ls, ui::WHITE, false, 4);
                    }
                }
            }
            Some(Connect::Confirm { value, other, gives, as_admin, .. }) => {
                let y = para(p, m, &trf("Does \u{201c}{}\u{201d} show the same number?", other), y, ls, ui::WHITE, true, 2);
                ui::text_raw(p, value, X, y + 10.0, big, ui::accent(), ui::ALIGN_LEFT, true);
                let y = y + big as f32 * 1.7;
                let y = para(p, m, "If it does, nobody else is listening. If it does not, do not connect.", y, hs, ui::DIM, false, 2);
                let more = match (gives, as_admin) {
                    (true, true) => "It gets all your data and can use your Reddit logins. It can also add and remove devices.",
                    (true, false) => "It gets all your data and can use your Reddit logins.",
                    (false, _) => "This TV gets the data of the other device, and its settings count. It can then use the Reddit logins of both.",
                };
                para(p, m, more, y + 12.0, hs, ui::DIM, false, 2);
            }
            Some(Connect::Waiting { value, other }) => {
                let y = para(p, m, &trf("Now confirm the number on \u{201c}{}\u{201d}:", other), y, ls, ui::WHITE, true, 2);
                ui::text_raw(p, value, X, y + 10.0, big, ui::accent(), ui::ALIGN_LEFT, true);
                ui::spinner(p, cx.views.now_ms, X + 40.0, y + big as f32 * 1.7 + 50.0);
            }
            Some(Connect::Done { .. }) => {
                let done = if v.is_first { "Ready. On your other devices, enter the same server and choose “Connect to another device”." } else { "Connected." };
                let y = para(p, m, done, y, ls, ui::accent(), true, 3);
                let who = if st.accounts.is_empty() { None } else { Some(crate::accounts::names(st).join(", u/")) };
                let y = para(p, m, &trf("Favourites on this TV: {}", &st.prefs.favorites.len().to_string()), y + 8.0, ls, ui::WHITE, false, 2);
                if let Some(who) = who {
                    para(p, m, &trf("Reddit accounts: u/{}", &who), y + 8.0, ls, ui::WHITE, false, 3);
                }
            }
            Some(Connect::Restored) => {
                para(p, m, "The server was restored from a backup. It may have older data than your other devices had.", y, ls, ui::WHITE, false, 4);
            }
            Some(Connect::Failed { trouble, error }) => {
                let y = para(p, m, sync::trouble_text(*trouble), y, ls, bad, true, 3);
                if let Some(e) = error {
                    para(p, m, &e.to_string(), y + 16.0, ui::sz(20), ui::FAINT, false, 4);
                }
            }
        }
        common::toast(p, m, cx);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::View;
    use kybisis_client::{State, Status};

    fn at(step: Connect) -> View {
        View { step: Some(step), ..Default::default() }
    }

    fn connected(is_admin: bool, state: State) -> View {
        View { status: Some(Status { state, pending: 0, is_connected: true, is_admin, synced_ms: None, progress: None, error: None }), ..Default::default() }
    }

    #[test]
    fn a_stray_ok_never_agrees() {
        let ask = |gives, count| at(Connect::Confirm { value: "1".into(), other: "TV".into(), gives, makes: false, as_admin: false, count });
        let before = [View::default(), at(Connect::Opening), at(Connect::Checking), at(Connect::Copying), connected(true, State::Current)];
        for v in [ask(true, 3), ask(false, 0), ask(false, 3), at(Connect::Restored), connected(true, State::Restored)] {
            let acts = acts(&v, true);
            assert!(matches!(acts[0], Act::Different | Act::Cancel | Act::Close), "{acts:?}");
            assert!(acts.len() <= ROWS);
            // Whatever row had the focus before, it is not one of these.
            assert!(before.iter().all(|b| base(b).abs_diff(base(&v)) >= ROWS as u32));
        }
        // Replacing is only a question when there is something to replace.
        assert!(acts(&ask(false, 3), true).contains(&Act::Same(false)));
        assert!(!acts(&ask(false, 0), true).contains(&Act::Same(false)));
        assert!(!acts(&ask(true, 3), true).contains(&Act::Same(false)));
    }

    #[test]
    fn a_new_tv_first_needs_a_server_and_then_an_answer() {
        assert_eq!(acts(&View::default(), false), [Act::Server, Act::Connect]);
        assert_eq!(acts(&View::default(), true), [Act::Connect, Act::Create, Act::Recover, Act::Server]);
        let before = View { status: Some(Status { is_connected: false, ..connected(true, State::Local).status.unwrap() }), ..Default::default() };
        assert_eq!(acts(&before, true), [Act::Connect, Act::Create, Act::Recover, Act::Server, Act::Earlier]);
        assert!(acts(&before, true).len() <= ROWS);
    }

    #[test]
    fn a_wrong_recovery_code_can_be_typed_again() {
        let code = |by_sheet| View { by_sheet, ..at(Connect::Code { code: None, trouble: None, is_renewed: false, is_created: false }) };
        assert_eq!(acts(&code(true), true), [Act::Recover, Act::Cancel]);
        assert_eq!(acts(&code(false), true), [Act::Cancel, Act::Code, Act::Server]);
        assert_eq!(sync::check_sheet("2e0s pzpt 2ead nn91 274x ywj0 8c00 o1f7"), None);
        assert!(sync::check_sheet("2E0S-PZPT-2EAD-NN91-274X-YWJ0-8C00-01F8").is_some());
        assert!(sync::check_sheet("123-456-789").is_some());
    }

    #[test]
    fn only_a_managing_tv_offers_what_it_may_do() {
        let managing = acts(&connected(true, State::Current), true);
        assert_eq!(managing, [Act::Close, Act::Connect, Act::Devices, Act::Sheet, Act::Earlier, Act::Disconnect]);
        assert!(managing.len() <= ROWS);
        assert_eq!(acts(&connected(true, State::Restored), true), [Act::Close, Act::UseRestored, Act::Disconnect]);
        for state in [State::Current, State::Restored] {
            assert_eq!(acts(&connected(false, state), true), [Act::Close, Act::Devices, Act::Earlier, Act::Disconnect]);
        }
        // A removed one connects again like a new one, also if it managed the others.
        for was_admin in [true, false] {
            let v = connected(was_admin, State::Removed);
            assert_eq!(acts(&v, true), [Act::Connect, Act::Create, Act::Recover, Act::Server, Act::Earlier]);
            assert!(v.is_removed() && !v.is_connected() && !v.is_admin());
        }
    }
}
