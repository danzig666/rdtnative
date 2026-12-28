//! Settings › Sync › Access code: a Kybisis recovery sheet, which connects a new device without another one at hand,
//! as often as needed, also when every device is lost. The page shows it whenever the user wants, if this TV made it or was connected with
//! it. Another one is made only after a question, because the earlier one stops working then.

use super::common::{self, State};
use super::signin::{draw_qr, qr_for};
use super::sync::para;
use crate::host::{Confirm, MenuKind, RdArg, RdFx, RdHost, RdMsg};
use crate::sync::Making;
use crate::ui::{self, icon::Kind as Icon, Row, VList};
use plx_machine::machine::{Cx, Effects, EntryId, FocusKey, Fx, GroupId, Handled, Machine, NavOp, ScreenEvent};
use plx_machine::present::Provenance;
use plx_ui::qr::QrCode;
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::Rect;
use std::borrow::Cow;

const G: GroupId = GroupId(1);
const BASE: u32 = 0x1000_0000;
const ROWS: usize = 2;
const X: f32 = 160.0;
const QR: Rect = Rect::new(1300.0, 500.0, 400.0, 400.0);

pub struct SheetScreen {
    list: VList,
    qr: Option<(String, QrCode)>,
    state: State,
}

impl SheetScreen {
    pub fn new(entry: EntryId) -> Self {
        SheetScreen {
            list: VList { entry, group: G, base: BASE, rect: Rect::new(1180.0, 250.0, 640.0, ROWS as f32 * 80.0), row_h: 80.0, text_size: 28 },
            qr: None,
            state: State("sheet".into()),
        }
    }

    /// The first row never changes anything: a page can come while the user presses OK.
    fn len(cx: &Cx<'_, RdHost>) -> usize {
        match cx.views.store.sheet {
            Making::No | Making::Failed(_) | Making::Made(_) => 2,
            Making::Waiting => 1,
        }
    }

    /// The rows of a finished sheet are others, so that no focus stays from before.
    fn list(&self, cx: &Cx<'_, RdHost>) -> VList {
        let base = if matches!(cx.views.store.sheet, Making::Made(_)) { BASE + ROWS as u32 } else { BASE };
        VList { base, text_size: ui::sz(26), ..self.list }
    }

    fn rows(cx: &Cx<'_, RdHost>) -> Vec<Row> {
        let make = |s| Row::new(s).icon(Icon::Key);
        match cx.views.store.sheet {
            Making::No if cx.views.store.sync.has_sheet => vec![Row::new("Back"), make("Replace it")],
            Making::No => vec![Row::new("Back"), make("Make an access code")],
            Making::Failed(_) => vec![Row::new("Back"), Row::new("Try again").icon(Icon::Repeat)],
            Making::Waiting => vec![Row::new("Back")],
            Making::Made(_) => vec![Row::new("Done").icon(Icon::Check), make("Replace it")],
        }
    }
}

impl Machine<RdHost> for SheetScreen {
    type Ev = ScreenEvent<RdHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) -> Handled {
        if let Some(a) = common::press_commit_as_activate(ev, cx, |_| true) {
            return self.step(&a, cx, fx);
        }
        match ev {
            ScreenEvent::Mount => {
                fx.push(Fx::App(RdFx::SyncShown));
                fx.push(Fx::App(RdFx::ShowSheet));
            }
            ScreenEvent::Unmount => fx.push(Fx::App(RdFx::ForgetSheet)),
            ScreenEvent::Async(_, RdMsg::Changed) | ScreenEvent::Uncover => fx.invalidate(Provenance::Lifecycle),
            ScreenEvent::Activate(e) => match self.list(cx).index(*e, Self::len(cx)) {
                Some(0) => fx.push(Fx::Nav(NavOp::Pop)),
                // The present one would stop working, so that takes a question. Not after a problem: it was answered.
                Some(_) if cx.views.store.sync.has_sheet && !matches!(cx.views.store.sheet, Making::Failed(_)) => {
                    fx.push(Fx::Nav(NavOp::Present(RdArg::Menu(MenuKind::Confirm(Confirm::NewSheet)))));
                }
                Some(_) => fx.push(Fx::App(RdFx::MakeSheet)),
                None => {}
            },
            ScreenEvent::Input(_) => return Handled::No,
            _ => {}
        }
        Handled::Yes
    }
}

impl Focusable<RdHost> for SheetScreen {
    fn groups(&self, cx: &Cx<'_, RdHost>, out: &mut Vec<GroupSpec>) {
        out.push(self.list(cx).spec(Self::len(cx)));
    }
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, RdHost>) -> Option<GroupId> {
        Some(G)
    }
    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, RdHost>) -> Step<u32> {
        self.list(cx).neighbour(key, dir, Self::len(cx))
    }
    fn place(&self, key: &u32, cx: &Cx<'_, RdHost>, _at: At) -> Option<Placed> {
        let n = Self::len(cx);
        self.list(cx).place(*key, n, self.list(cx).focused(cx, n))
    }
    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        if self.list(cx).index(want.elem, Self::len(cx)).is_some() {
            want
        } else {
            self.list(cx).key(0)
        }
    }
    fn seat(&self, _g: GroupId, _from: Placed, cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        self.list(cx).key(0)
    }
}

impl Screen<RdHost> for SheetScreen {
    fn name(&self) -> &'static str {
        "sheet"
    }
    fn state(&self) -> &dyn plx_machine::machine::LogicalState {
        &self.state
    }
    fn crumb(&self, _cx: &Cx<'_, RdHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut plx_ui::frame::Budget, _cx: &Cx<'_, RdHost>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, RdHost>) {
        let (p, cx, m) = (f.painter, f.cx, f.measure);
        let st = cx.views.store;
        ui::text(p, "Access code", X, 60.0, ui::sz(48), ui::WHITE, ui::ALIGN_LEFT, true);
        let rows = Self::rows(cx);
        let list = self.list(cx);
        list.draw(p, m, &rows, list.focused(cx, rows.len()));
        list.stops(f, rows.len());

        let (ls, hs) = (ui::sz(28), ui::sz(24));
        let bad = [1.0, 0.55, 0.5, 1.0];
        let y = 170.0;
        match &st.sheet {
            Making::Waiting => {
                ui::spinner(p, cx.views.now_ms, X + 40.0, y + 60.0);
                ui::text(p, "Making the access code\u{2026}", X + 110.0, y + 40.0, ls, ui::WHITE, ui::ALIGN_LEFT, true);
            }
            Making::Made(sheet) => {
                let y = para(p, m, "It connects new devices, as often as you like. Keep a photo or a copy outside your devices, in case you lose them all.", y, ls, ui::accent(), true, 3) + 24.0;
                // Two lines, so that it is easy to copy.
                let (one, two) = sheet.code.split_at(sheet.code.len().min(20));
                let big = ui::sz(48);
                ui::text_raw(p, one, X, y, big, ui::WHITE, ui::ALIGN_LEFT, true);
                ui::text_raw(p, two, X, y + big as f32 * 1.4, big, ui::WHITE, ui::ALIGN_LEFT, true);
                let y = y + big as f32 * 2.8 + 24.0;
                let server = sheet.link.split("/c#").next().unwrap_or_default();
                let y = para(p, m, &format!("{} {server}", crate::i18n::tr("Server:")), y, ls, ui::WHITE, false, 2);
                let y = para(p, m, "On a new TV, enter this server, choose \u{201c}I have an access code\u{201d} and type it.", y + 24.0, hs, ui::DIM, false, 3);
                let y = para(p, m, "Whoever has it can read everything you share, use your Reddit logins, and add and remove devices.", y + 12.0, hs, ui::DIM, false, 3);
                if sheet.earlier_lingers {
                    para(p, m, "The earlier code may still work until you make another one.", y + 12.0, hs, bad, true, 2);
                }
                qr_for(&mut self.qr, Some(&sheet.link), QR);
                draw_qr(p, &self.qr, QR);
            }
            Making::No | Making::Failed(_) => {
                let mut y = y;
                if let Making::Failed(e) = &st.sheet {
                    y = para(p, m, "The access code could not be made", y, ls, bad, true, 2);
                    y = para(p, m, e, y + 8.0, ui::sz(20), ui::FAINT, false, 3) + 24.0;
                }
                y = para(p, m, "It connects new devices without another one nearby, as often as you like. It also gets your data back if you lose every device, as long as the server still has it.", y, ls, ui::WHITE, false, 5);
                let now = if st.sync.has_sheet { "There is one, but this TV cannot show it: it was made on another device or with an older version. Look there, or replace it." } else { "You have none yet." };
                para(p, m, now, y + 24.0, hs, ui::DIM, false, 3);
            }
        }
        common::toast(p, m, cx);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}
