use std::cell::{Cell, RefCell};
use std::sync::{Mutex, OnceLock};

use gpui::{Context, KeyDownEvent, KeyUpEvent, Keystroke};

pub use phoenix_backend::types::keybind::{ACTIONS, Action, Keybind};

pub trait KeybindHost: Sized + 'static {
    fn keybinds(&self) -> &[Keybind];
    fn keybinds_suspended(&self) -> bool;
    fn keybind_available(&self, action: Action) -> bool;
    fn keybind_hold(&self, action: Action, down: bool);
    fn keybind_trigger(&mut self, bind: &Keybind, cx: &mut Context<Self>);
    fn keybind_recorded(&mut self, id: u64, shortcut: String, cx: &mut Context<Self>);
    fn apply_global_keybinds(list: Vec<(String, String, String)>);
}

pub fn stroke_string(k: &Keystroke) -> String {
    let mut parts = Vec::new();
    if k.modifiers.control {
        parts.push("ctrl");
    }
    if k.modifiers.alt {
        parts.push("alt");
    }
    if k.modifiers.shift {
        parts.push("shift");
    }
    if k.modifiers.platform {
        parts.push("super");
    }
    parts.push(k.key.as_str());
    parts.join("-")
}

pub fn add(list: &mut Vec<Keybind>) -> u64 {
    let id = list.iter().map(|k| k.id + 1).max().unwrap_or(0);
    list.push(Keybind { id, action: Action::Unassigned, shortcut: String::new(), enabled: true, channel: None });
    id
}

thread_local! {
    static RECORDING: Cell<Option<u64>> = const { Cell::new(None) };
    static HELD: RefCell<Vec<Keybind>> = const { RefCell::new(Vec::new()) };
}

pub fn recording() -> Option<u64> {
    RECORDING.with(Cell::get)
}

pub fn set_recording(id: Option<u64>) {
    RECORDING.with(|r| r.set(id));
}

pub fn portal_id(id: u64) -> String {
    format!("kb-{id}")
}

type Bound = Option<Vec<(String, String)>>;

fn portal() -> &'static Mutex<Bound> {
    static P: OnceLock<Mutex<Bound>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(None))
}

pub fn set_portal(bound: Option<Vec<(String, String)>>) {
    if let Ok(mut p) = portal().lock() {
        *p = bound;
    }
}

pub fn portal_active() -> bool {
    portal().lock().is_ok_and(|p| p.is_some())
}

pub fn portal_trigger(id: u64) -> Option<Option<String>> {
    let p = portal().lock().ok()?;
    let list = p.as_ref()?;
    let key = portal_id(id);
    Some(list.iter().find(|(i, _)| *i == key).map(|(_, d)| d.clone()))
}

#[cfg(windows)]
fn windows_bound() -> &'static Mutex<Vec<(String, String)>> {
    static BOUND: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();
    BOUND.get_or_init(Mutex::default)
}

fn portal_bound(id: u64) -> bool {
    #[cfg(windows)]
    if windows_bound().lock().is_ok_and(|keys| keys.iter().any(|(key, _)| key == &portal_id(id))) {
        return true;
    }
    matches!(portal_trigger(id), Some(Some(_)))
}

type GlobalTx = futures::channel::mpsc::UnboundedSender<(u64, bool)>;

fn global_tx() -> &'static Mutex<Option<GlobalTx>> {
    static T: OnceLock<Mutex<Option<GlobalTx>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(None))
}

pub fn global_event(id: &str, down: bool) {
    let Some(n) = id.strip_prefix("kb-").and_then(|n| n.parse::<u64>().ok()) else { return };
    if let Ok(tx) = global_tx().lock()
        && let Some(tx) = tx.as_ref()
    {
        let _ = tx.unbounded_send((n, down));
    }
}

pub fn listen<H: KeybindHost>(cx: &mut Context<H>) {
    let Ok(mut slot) = global_tx().lock() else { return };
    if slot.is_some() {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<(u64, bool)>();
    *slot = Some(tx);
    drop(slot);
    cx.spawn(async move |this, cx| {
        use futures::StreamExt;
        while let Some((id, down)) = rx.next().await {
            if this.update(cx, |app: &mut H, cx| on_global(app, id, down, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

pub fn global_list(list: &[Keybind]) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = list
        .iter()
        .filter(|b| b.enabled && b.action != Action::Unassigned && !b.shortcut.is_empty())
        .map(|b| (portal_id(b.id), b.action.label().to_string(), b.shortcut.clone()))
        .collect();
    out.sort();
    out
}

pub fn sync_global<H: KeybindHost>(app: &H) {
    if phoenix_api::rest::guard::agent_session() {
        return;
    }
    #[cfg(windows)]
    sync_windows(app);
    #[cfg(target_os = "linux")]
    sync_portal(app);
}

pub fn windows_keys(list: &[Keybind], available: impl Fn(Action) -> bool) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = global_list(list).into_iter().map(|(id, _, shortcut)| (id, shortcut)).collect();
    keys.retain(|(id, _)| list.iter().find(|b| portal_id(b.id) == *id).is_some_and(|b| available(b.action)));
    keys
}

#[cfg(windows)]
fn sync_windows<H: KeybindHost>(app: &H) {
    thread_local! {
        static WORKER: RefCell<Option<phoenix_voice::win_hotkey::Worker>> = const { RefCell::new(None) };
        static LAST: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    }
    let keys = windows_keys(app.keybinds(), |a| app.keybind_available(a));
    let changed = LAST.with(|last| *last.borrow() != keys);
    if !changed {
        return;
    }
    WORKER.with(|slot| {
        let mut worker = slot.borrow_mut();
        if worker.is_none() {
            *worker = phoenix_voice::win_hotkey::Worker::start(
                global_event,
                |keys| {
                    if let Ok(mut bound) = windows_bound().lock() {
                        *bound = keys;
                    }
                },
            ).ok();
        }
        if worker.as_ref().is_some_and(|worker| worker.replace(keys.clone())) {
            LAST.with(|last| *last.borrow_mut() = keys);
        }
    });
}

#[cfg(target_os = "linux")]
fn sync_portal<H: KeybindHost>(app: &H) {
    thread_local! {
        static LAST: RefCell<Bound> = const { RefCell::new(None) };
    }
    if phoenix_api::rest::guard::agent_session() {
        return;
    }
    let list = global_list(app.keybinds());
    let keys: Vec<(String, String)> = list.iter().map(|(i, _, k)| (i.clone(), k.clone())).collect();
    let changed = LAST.with(|l| {
        let mut l = l.borrow_mut();
        if l.as_ref() == Some(&keys) {
            return false;
        }
        *l = Some(keys);
        true
    });
    if changed {
        H::apply_global_keybinds(list);
    }
}

fn on_global<H: KeybindHost>(app: &mut H, id: u64, down: bool, cx: &mut Context<H>) {
    if app.keybinds_suspended() {
        return;
    }
    let Some(b) = app.keybinds().iter().find(|b| b.id == id && b.enabled).cloned() else { return };
    if b.action.hold() {
        app.keybind_hold(b.action, down);
    } else if !down {
        app.keybind_trigger(&b, cx);
    }
}

pub fn on_key_down<H: KeybindHost>(app: &mut H, ev: &KeyDownEvent, cx: &mut Context<H>) -> bool {
    if let Some(id) = recording() {
        set_recording(None);
        if ev.keystroke.key != "escape" {
            app.keybind_recorded(id, stroke_string(&ev.keystroke), cx);
        }
        cx.stop_propagation();
        cx.notify();
        return true;
    }
    if ev.is_held || app.keybinds_suspended() {
        return false;
    }
    let stroke = stroke_string(&ev.keystroke);
    let hits: Vec<Keybind> = app.keybinds().iter().filter(|b| b.fires_on(&stroke) && app.keybind_available(b.action) && !portal_bound(b.id)).cloned().collect();
    for b in hits {
        if b.action.hold() {
            app.keybind_hold(b.action, true);
        }
        HELD.with(|h| h.borrow_mut().push(b));
    }
    false
}

pub fn on_key_up<H: KeybindHost>(app: &mut H, ev: &KeyUpEvent, cx: &mut Context<H>) {
    let released: Vec<Keybind> = HELD.with(|h| {
        let mut h = h.borrow_mut();
        let (out, keep): (Vec<Keybind>, Vec<Keybind>) = h.drain(..).partition(|b| phoenix_voice_session::ptt::base_key(&b.shortcut) == ev.keystroke.key);
        *h = keep;
        out
    });
    for b in released {
        if b.action.hold() {
            app.keybind_hold(b.action, false);
        } else {
            app.keybind_trigger(&b, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keybinds_roundtrip_and_ids_follow_the_client() {
        let mut list = Vec::new();
        assert_eq!(add(&mut list), 0);
        assert_eq!(add(&mut list), 1);
        assert_eq!(list[1].action, Action::Unassigned);
        assert!(list[1].enabled && list[1].shortcut.is_empty());
        list[0] = Keybind { id: 0, action: Action::SwitchToVoiceChannel, shortcut: "ctrl-shift-v".into(), enabled: false, channel: Some(42) };
        for k in &list {
            assert_eq!(Keybind::from_json(&k.to_json()).as_ref(), Some(k));
        }
        for a in ACTIONS {
            assert_eq!(Action::from_code(a.code()), *a);
        }
        assert_eq!(Action::from_code("TOGGLE_OVERLAY"), Action::ToggleOverlay);
    }

    #[test]
    fn global_list_keeps_live_bindings_and_routes_portal_ids() {
        let k = |id, action, shortcut: &str, enabled| Keybind { id, action, shortcut: shortcut.into(), enabled, channel: None };
        let list = vec![k(3, Action::ToggleMute, "ctrl-m", true), k(1, Action::Unassigned, "f9", true), k(2, Action::ToggleDeafen, "", true), k(4, Action::PushToMute, "f10", false), k(0, Action::PushToTalk, "f8", true)];
        let ids: Vec<String> = global_list(&list).into_iter().map(|(i, _, _)| i).collect();
        assert_eq!(ids, ["kb-0", "kb-3"]);
        set_portal(Some(vec![("kb-3".into(), "Ctrl+M".into())]));
        assert_eq!(portal_trigger(3), Some(Some("Ctrl+M".into())));
        assert_eq!(portal_trigger(0), Some(None));
        assert!(portal_bound(3) && !portal_bound(0));
        set_portal(None);
        assert_eq!(portal_trigger(3), None);
    }

    #[test]
    fn windows_binds_every_live_global_keybind_it_can_use() {
        let k = |id, action, shortcut: &str, enabled| Keybind { id, action, shortcut: shortcut.into(), enabled, channel: None };
        let list = vec![
            k(0, Action::PushToTalk, "f8", true),
            k(1, Action::ToggleMute, "ctrl-shift-m", true),
            k(2, Action::ToggleDeafen, "ctrl-shift-d", true),
            k(3, Action::SaveClip, "alt-f9", true),
            k(4, Action::PushToMute, "f10", false),
            k(5, Action::Unassigned, "f11", true),
        ];
        let keys = windows_keys(&list, |a| a != Action::SaveClip);
        assert_eq!(keys, [("kb-0".into(), "f8".into()), ("kb-1".into(), "ctrl-shift-m".into()), ("kb-2".into(), "ctrl-shift-d".into())]);
    }

    #[test]
    fn keystrokes_become_bindings() {
        let k = gpui::Keystroke::parse("ctrl-a").unwrap();
        assert_eq!(stroke_string(&k), "ctrl-a");
    }
}
