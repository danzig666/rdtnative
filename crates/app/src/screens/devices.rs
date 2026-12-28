//! Settings › Sync › Devices: who shares this data, and for one of them what is known about it, its
//! name, and ending its access. The first row never changes anything.

use super::common::{self, State};
use super::sync::para;
use crate::devices::{Device, Key};
use crate::host::{Confirm, MenuKind, RdArg, RdFx, RdHost, RdMsg, Typing};
use crate::i18n::tr;
use crate::ui::{self, icon::Kind as Icon, Row, VList};
use plx_machine::machine::{Cx, Effects, EntryId, FocusKey, Fx, GroupId, Handled, Machine, NavOp, ScreenEvent};
use plx_machine::present::Provenance;
use plx_ui::screen::{At, Dir, DrawFrame, Focusable, GroupSpec, Placed, RenderStrategy, Screen, Step};
use plx_ui::Rect;
use std::borrow::Cow;

const G: GroupId = GroupId(1);
const BASE: u32 = 0x1000_0000;
const X: f32 = 160.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Back,
    Rename,
    Remove,
}

/// What can be done with one device. `None`: it is not connected any more.
fn acts(d: Option<&Device>, is_admin: bool, is_busy: bool) -> &'static [Act] {
    match d {
        Some(d) if is_admin && !d.is_this && !is_busy => &[Act::Back, Act::Rename, Act::Remove],
        Some(_) if !is_busy => &[Act::Back, Act::Rename],
        _ => &[Act::Back],
    }
}

pub struct DevicesScreen {
    list: VList,
    /// None: the list of all.
    key: Option<Key>,
    /// To say who is gone.
    name: String,
    state: State,
}

impl DevicesScreen {
    pub fn new(entry: EntryId, key: Option<Key>) -> Self {
        let rect = if key.is_some() { Rect::new(1180.0, 330.0, 640.0, 240.0) } else { Rect::new(X, 250.0, 1400.0, 760.0) };
        DevicesScreen {
            list: VList { entry, group: G, base: BASE, rect, row_h: 80.0, text_size: 28 },
            key,
            name: String::new(),
            state: State(if key.is_some() { "device" } else { "devices" }.into()),
        }
    }

    fn list(&self) -> VList {
        VList { text_size: ui::sz(26), ..self.list }
    }

    fn device<'a>(&self, cx: &'a Cx<'_, RdHost>) -> Option<&'a Device> {
        cx.views.store.sync.devices.iter().find(|d| Some(d.key) == self.key)
    }

    fn acts(&self, cx: &Cx<'_, RdHost>) -> &'static [Act] {
        let st = cx.views.store;
        acts(self.device(cx), st.sync.is_admin(), st.removing.is_some())
    }

    fn len(&self, cx: &Cx<'_, RdHost>) -> usize {
        match self.key {
            None => 1 + cx.views.store.sync.devices.len(),
            Some(_) => self.acts(cx).len(),
        }
    }

    fn rows(&self, cx: &Cx<'_, RdHost>) -> Vec<Row> {
        if self.key.is_none() {
            let of = |d: &Device| Row::new(d.name.clone()).icon(Icon::Info).value(role(d)).raw();
            return std::iter::once(Row::new("Back")).chain(cx.views.store.sync.devices.iter().map(of)).collect();
        }
        self.acts(cx)
            .iter()
            .map(|a| match a {
                Act::Back => Row::new("Back"),
                Act::Rename => Row::new("Rename").icon(Icon::Key),
                Act::Remove => Row::new("Remove this device").icon(Icon::Leave),
            })
            .collect()
    }

    fn activate(&self, i: usize, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        let Some(key) = self.key else {
            let to = i.checked_sub(1).and_then(|i| cx.views.store.sync.devices.get(i));
            fx.push(Fx::Nav(to.map_or(NavOp::Pop, |d| NavOp::Push(RdArg::Device(d.key)))));
            return;
        };
        match self.acts(cx).get(i) {
            Some(Act::Back) => fx.push(Fx::Nav(NavOp::Pop)),
            Some(Act::Rename) => fx.push(Fx::Nav(NavOp::Push(RdArg::Type(Typing::DeviceName(key))))),
            Some(Act::Remove) => {
                let name = self.device(cx).map(|d| d.name.clone()).unwrap_or_default();
                fx.push(Fx::Nav(NavOp::Present(RdArg::Menu(MenuKind::Confirm(Confirm::RemoveDevice(key, name))))));
            }
            None => {}
        }
    }
}

/// This TV, or when the other one was last there.
fn role(d: &Device) -> String {
    match d.seen_ms {
        _ if d.is_this => tr("this TV").to_owned(),
        Some(at) => tr("Last used: {}").replace("{}", &common::date(at as u64)),
        None => String::new(),
    }
}

impl Machine<RdHost> for DevicesScreen {
    type Ev = ScreenEvent<RdHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) -> Handled {
        if let Some(a) = common::press_commit_as_activate(ev, cx, |_| true) {
            return self.step(&a, cx, fx);
        }
        match ev {
            ScreenEvent::Mount => fx.push(Fx::App(RdFx::SyncShown)),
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

impl Focusable<RdHost> for DevicesScreen {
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

impl Screen<RdHost> for DevicesScreen {
    fn name(&self) -> &'static str {
        "devices"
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
        let (ls, hs) = (ui::sz(28), ui::sz(24));
        let bad = [1.0, 0.55, 0.5, 1.0];
        let y = 170.0;
        let device = self.device(cx).cloned();
        if let Some(d) = &device {
            self.name.clone_from(&d.name);
        }
        let title = if self.key.is_some() { self.name.as_str() } else { tr("Devices") };
        ui::text_cut(p, m, title, X, 60.0, 1600.0, ui::sz(48), ui::WHITE, ui::ALIGN_LEFT, true);
        match (&device, self.key) {
            (_, None) => {
                para(p, m, "They share your settings, lists and Reddit logins. OK shows more about one.", 150.0, ui::sz(26), ui::DIM, false, 2);
            }
            (Some(d), _) => {
                let mut y = y;
                if st.removing == self.key {
                    ui::spinner(p, cx.views.now_ms, X + 40.0, y + 60.0);
                    ui::text(p, "Removing it\u{2026}", X + 110.0, y + 40.0, ls, ui::WHITE, ui::ALIGN_LEFT, true);
                    y += 130.0;
                } else if let Some((_, e)) = st.not_removed.as_ref().filter(|(k, _)| Some(*k) == self.key) {
                    y = para(p, m, "It could not be removed", y, ls, bad, true, 1);
                    y = para(p, m, e, y + 8.0, ui::sz(20), ui::FAINT, false, 3) + 24.0;
                }
                let date = |ms: Option<i64>| ms.map(|ms| common::date(ms as u64));
                let version = d.version.as_ref().map(|v| format!("rdtnative {v}"));
                let system = d.system.as_ref().map(|s| format!("webOS {s}"));
                let facts = [("Model", d.model.clone()), ("System", system), ("App", version), ("Connected since", date(d.added_ms)), ("Last used", date(d.seen_ms))];
                for (what, value) in facts {
                    let Some(value) = value else { continue };
                    ui::text(p, what, X, y, ls, ui::DIM, ui::ALIGN_LEFT, false);
                    ui::text_cut(p, m, &value, X + 330.0, y, 610.0, ls, ui::WHITE, ui::ALIGN_LEFT, false);
                    y += ls as f32 * 1.7;
                }
                let role = if d.is_admin { "It can add and remove devices." } else { "It cannot add or remove devices." };
                y = para(p, m, role, y + 16.0, hs, ui::DIM, false, 2);
                if !st.sync.is_admin() {
                    para(p, m, "To remove a device, use one that manages the others.", y + 8.0, hs, ui::DIM, false, 2);
                }
            }
            (None, _) => {
                let y = para(p, m, "This device is not connected any more.", y, ls, ui::accent(), true, 2);
                if st.sync.has_sheet {
                    para(p, m, "Could somebody with that device know the access code? Then make a new one, because the code would let it in again.", y + 16.0, ls, ui::WHITE, false, 4);
                }
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_device_can_be_removed_and_only_by_a_managing_one() {
        let device = |is_this| Device { key: [1; 32], name: "TV".into(), is_admin: true, is_this, model: None, system: None, version: None, added_ms: None, seen_ms: None };
        assert_eq!(acts(Some(&device(false)), true, false), [Act::Back, Act::Rename, Act::Remove]);
        assert_eq!(acts(Some(&device(true)), true, false), [Act::Back, Act::Rename]);
        assert_eq!(acts(Some(&device(false)), false, false), [Act::Back, Act::Rename]);
        assert_eq!(acts(Some(&device(false)), true, true), [Act::Back]);
        assert_eq!(acts(None, true, false), [Act::Back]);
    }
}
