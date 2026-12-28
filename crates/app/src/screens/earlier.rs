//! Settings › Sync › Earlier versions (`crate::earlier`): the times, and for one of them what was
//! different, to choose what comes back. The first row never changes anything: a page can come
//! while the user presses OK.

use super::common::{self, State};
use super::sync::para;
use crate::earlier::{Change, Earlier, What};
use crate::host::{RdArg, RdFx, RdHost, RdMsg};
use crate::i18n::tr;
use crate::ui::{self, icon::Kind as Icon, Row, VList};
use kybisis_client::{RecordKey, Why};
use plx_machine::machine::{Cx, Effects, EntryId, FocusKey, Fx, GroupId, Handled, Machine, NavOp, ScreenEvent};
use plx_machine::present::Provenance;
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::Rect;
use std::borrow::Cow;
use std::collections::BTreeSet;

const G: GroupId = GroupId(1);
const BASE: u32 = 0x1000_0000;
const X: f32 = 160.0;
/// The rows before the changes: all or none, and restore.
const HEAD: usize = 2;

pub struct EarlierScreen {
    list: VList,
    /// None: the list of times.
    point: Option<i64>,
    /// What stays as it is now.
    off: BTreeSet<RecordKey>,
    state: State,
}

impl EarlierScreen {
    pub fn new(entry: EntryId, point: Option<i64>) -> Self {
        EarlierScreen {
            list: VList { entry, group: G, base: BASE, rect: Rect::new(X, 280.0, 1400.0, 720.0), row_h: 72.0, text_size: 28 },
            point,
            off: BTreeSet::new(),
            state: State(format!("earlier {point:?}")),
        }
    }

    fn list(&self) -> VList {
        VList { text_size: ui::sz(26), ..self.list }
    }

    fn changes<'a>(&self, all: &'a [Earlier]) -> &'a [Change] {
        all.iter().find(|e| Some(e.id) == self.point).map_or(&[], |e| &e.changes)
    }

    fn len(&self, cx: &Cx<'_, RdHost>) -> usize {
        let all = cx.views.store.earlier.as_deref().unwrap_or_default();
        match self.point {
            None => all.len().max(1),
            Some(_) => match self.changes(all).len() {
                0 => 1,
                n => HEAD + n,
            },
        }
    }

    fn chosen(&self, changes: &[Change]) -> BTreeSet<RecordKey> {
        changes.iter().map(|c| c.key.clone()).filter(|k| !self.off.contains(k)).collect()
    }

    fn rows(&self, cx: &Cx<'_, RdHost>) -> Vec<Row> {
        let all = cx.views.store.earlier.as_deref().unwrap_or_default();
        let changes = self.changes(all);
        if self.len(cx) == 1 && (self.point.is_some() || all.is_empty()) {
            return vec![Row::new("Back")];
        }
        if self.point.is_none() {
            return all.iter().map(|e| Row::new(title(e)).value(tr("Different: {}").replace("{}", &e.changes.len().to_string())).raw()).collect();
        }
        let n = self.chosen(changes).len();
        let mut rows = vec![
            Row::new(if n > 0 { "Select none" } else { "Select all" }).icon(Icon::List),
            Row::new(tr("Restore what is selected ({})").replace("{}", &n.to_string())).icon(Icon::Repeat).raw(),
        ];
        rows.extend(changes.iter().map(|c| {
            let what = match &c.what {
                What::Back => tr("comes back").to_owned(),
                What::Gone => tr("is removed, it was added later").to_owned(),
                What::Value(v) => tr("back to: {}").replace("{}", v),
            };
            let on = !self.off.contains(&c.key);
            let row = Row::new(c.label.clone()).value(what).active(on).raw();
            if on { row.icon(Icon::Check) } else { row }
        }));
        rows
    }

    fn activate(&mut self, i: usize, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        let all = cx.views.store.earlier.as_deref().unwrap_or_default();
        let Some(point) = self.point else {
            fx.push(Fx::Nav(all.get(i).map_or(NavOp::Pop, |e| NavOp::Push(RdArg::EarlierAt(e.id)))));
            return;
        };
        let changes = self.changes(all);
        if changes.is_empty() {
            fx.push(Fx::Nav(NavOp::Pop));
            return;
        }
        let chosen = self.chosen(changes);
        match i {
            0 if chosen.is_empty() => self.off.clear(),
            0 => self.off.extend(chosen),
            1 if chosen.is_empty() => {}
            1 => {
                fx.push(Fx::App(RdFx::RestoreEarlier(point, chosen)));
                fx.push(Fx::Nav(NavOp::PopToArg(RdArg::Sync)));
            }
            _ => {
                if let Some(c) = changes.get(i - HEAD) {
                    if !self.off.remove(&c.key) {
                        self.off.insert(c.key.clone());
                    }
                }
            }
        }
        fx.invalidate(Provenance::Input);
    }
}

fn title(e: &Earlier) -> String {
    let at = common::date_time(e.at_ms);
    match e.why {
        Why::Change => at,
        Why::Connect => format!("{at} \u{b7} {}", tr("before connecting")),
        Why::Import => format!("{at} \u{b7} {}", tr("before an import")),
        Why::Restore => format!("{at} \u{b7} {}", tr("before a restore")),
    }
}

impl Machine<RdHost> for EarlierScreen {
    type Ev = ScreenEvent<RdHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) -> Handled {
        if let Some(a) = common::press_commit_as_activate(ev, cx, |_| true) {
            return self.step(&a, cx, fx);
        }
        match ev {
            ScreenEvent::Mount if self.point.is_none() => fx.push(Fx::App(RdFx::LoadEarlier)),
            ScreenEvent::Async(_, RdMsg::Changed) | ScreenEvent::Uncover => fx.invalidate(Provenance::Lifecycle),
            ScreenEvent::Activate(e) => {
                if let Some(i) = self.list().index(*e, self.len(cx)) {
                    self.activate(i, cx, fx);
                }
            }
            ScreenEvent::Input(_) => return Handled::No,
            _ => {}
        }
        Handled::Yes
    }
}

impl Focusable<RdHost> for EarlierScreen {
    fn groups(&self, cx: &Cx<'_, RdHost>, out: &mut Vec<GroupSpec>) {
        out.push(self.list().spec(self.len(cx)));
    }
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, RdHost>) -> Option<GroupId> {
        Some(G)
    }
    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, RdHost>) -> Step<u32> {
        self.list().neighbour(key, dir, self.len(cx))
    }
    fn place(&self, key: &u32, cx: &Cx<'_, RdHost>, _at: At) -> Option<Placed> {
        let n = self.len(cx);
        self.list().place(*key, n, self.list().focused(cx, n))
    }
    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        if self.list().index(want.elem, self.len(cx)).is_some() {
            want
        } else {
            self.list().key(0)
        }
    }
    fn seat(&self, _g: GroupId, _from: Placed, _cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        self.list().key(0)
    }
}

impl Screen<RdHost> for EarlierScreen {
    fn name(&self) -> &'static str {
        "earlier"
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
        let earlier = cx.views.store.earlier.as_deref();
        let all = earlier.unwrap_or_default();
        let at = all.iter().find(|e| Some(e.id) == self.point);
        ui::text_raw(p, &at.map_or_else(|| tr("Earlier versions").to_owned(), title), X, 60.0, ui::sz(48), ui::WHITE, ui::ALIGN_LEFT, true);
        let about = match (self.point, earlier) {
            (_, None) => "Looking for earlier versions\u{2026}",
            (None, Some([])) => "Nothing in your lists or settings was different before. This TV remembers earlier versions from now on.",
            (None, _) => "What did your lists and settings look like then? Reddit logins and the API key are not part of this.",
            (Some(_), _) if at.is_none() => "Everything is the same now as it was then.",
            _ => "OK selects. What is selected becomes what it was then, on all your connected devices.",
        };
        para(p, m, about, 150.0, ui::sz(26), ui::DIM, false, 3);
        let rows = self.rows(cx);
        let list = self.list();
        list.draw(p, m, &rows, list.focused(cx, rows.len()));
        list.stops(f, rows.len());
        common::toast(p, m, cx);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}
