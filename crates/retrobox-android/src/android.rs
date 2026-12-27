#[path = "catalog.rs"]
mod catalog;
#[cfg(debug_assertions)]
#[path = "checks.rs"]
mod checks;
#[path = "cloud.rs"]
mod cloud;
#[path = "events.rs"]
mod events;
#[path = "progress.rs"]
mod progress;
#[path = "session.rs"]
mod session;
use catalog::Command;
use slint::Model;
use slint::{
    android::android_activity::{MainEvent, PollEvent},
    ComponentHandle,
};
use std::sync::atomic::Ordering;

slint::slint! {
    #[edition = "1.19"]
    import { LibraryShell, GameRow } from "./src/library_shell.slint";
    import { Icon } from "../retrobox-ui/ui/components/icon.slint";
    import { Theme } from "../retrobox-ui/ui/theme.slint";
    import { NesVirtualPad } from "../retrobox-ui/ui/components/virtual_pad.slint";
    component Action inherits Rectangle {
        in property <string> label;
        in property <bool> secondary;
        in property <bool> highlighted;
        callback clicked();
        height: 48px;
        border-radius: Theme.radius-chip; border-width: highlighted ? 3px : 1px; border-color: highlighted ? Theme.focus-ring : Theme.border-subtle;
        background: hit.pressed ? #b74860 : secondary ? Theme.bg-surface-hover : Theme.accent;
        drop-shadow-blur: !secondary && !highlighted ? 16px : 0px; drop-shadow-color: #FF405B55;
        Text {
            text: root.label;
            font-size: 16px;
            font-weight: 700;
            color: Theme.text-primary;
            horizontal-alignment: center;
            vertical-alignment: center;
        }
        hit := TouchArea { clicked => { root.clicked(); } }
    }
    export component StartupWindow inherits Window {
        background: @linear-gradient(168deg,#162e50,Theme.bg-elevated 45%,Theme.bg-canvas);
        in property <string> version-label: "0.3.1  ·  ARM64";
        in property <int> sync-state: 0;
        in property <image> frame;
        in property <string> status;
        in property <bool> running;
        in property <bool> busy;
        in property <bool> importing;
        in property <[GameRow]> games;
        in property <[GameRow]> results;
        in-out property <bool> recent;
        in-out property <string> query;
        in-out property <bool> settings;
        in-out property <bool> search-open;
        callback filter(bool,string,bool);
        callback edit-text(int);
        callback persist();
        in-out property <string> dialog-kind;
        in-out property <string> dialog-title;
        in-out property <string> dialog-detail;
        in property <[string]> dialog-backups;
        in-out property <string> dialog-f1;
        in-out property <string> dialog-f2;
        in-out property <string> dialog-f3;
        in-out property <int> dialog-slot: 101;
        callback dialog-cancel();
        callback dialog-submit(string, string, string);
        changed tab => { root.filter(root.tab == 2,root.query,root.recent); }
        changed query => { root.filter(root.tab == 2,root.query,root.recent); }
        changed recent => { root.filter(root.tab == 2,root.query,root.recent); }
        in property <[bool]> slots;
        callback inspect(int);
        callback source(int) -> int;
        callback change(int,bool);
        in-out property <int> tab;
        in-out property <int> detail: -1;
        in-out property <int> confirm;
        in property <int> mask;
        in property <bool> waiting;
        in-out property <int> menu: 0;
        in-out property <int> size-index: 1;
        in-out property <int> position-index: 0;
        in-out property <int> opacity-index: 1;
        out property <length> side: max(18px, max(root.safe-area-insets.left, root.safe-area-insets.right));
        out property <length> pad-width: root.width - 2 * root.side;
        private property <length> edge: max(18px, root.safe-area-insets.bottom);
        private property <length> top-edge: max(24px, root.safe-area-insets.top);
        private property <bool> wide: root.width > root.height;
        out property <length> unit: max(1px, min(44px + 6px * size-index, pad-width / 5.8, (root.height - edge - top-edge - 110px) / 3));
        out property <length> pad-bottom: root.height - edge;
        out property <length> pad-top: max(top-edge + 52px, pad-bottom - 54px - 3 * unit - position-index * 18px);
        in property <string> notice;
        in property <bool> saving;
        private property <int> slot: 0;
        callback save-action(int, int);
        callback raw(int, int, float, float);
        callback pause-game(bool);
        function show-menu(next: int) {
            if root.saving { return; }
            if root.menu == 3 && next != 3 {root.persist();}
            root.menu = next;
            root.pause-game(next != 0);
        }
        in-out property <bool> pad-mode;
        private property <int> choice;
        in-out property <int> held-direction;
        private property <bool> repeating;
        changed menu => {root.choice = 0; root.held-direction = 0;}
        changed running => {root.held-direction = 0;}
        changed held-direction => {root.repeating = false;}
        Timer {
            running: root.held-direction != 0 && (!root.running || root.menu > 0) && !root.busy;
            interval: root.repeating ? 120ms : 320ms;
            triggered => {root.repeating = true; root.navigate(root.held-direction);}
        }
        callback navigate(int);
        navigate(k) => {
            root.pad-mode = true;
            if !root.running {shell.navigate(k);return;}
            if root.saving {return;}
            if root.menu == 0 {
                if k == 8192 || k == 4096 {root.show-menu(1);}
                return;
            }
            if k == 1 {root.show-menu(root.menu == 1 ? 0 : 1);return;}
            let count = root.menu == 2 ? 2 : 4;
            if k == 64 || k == 128 || k == 16 || k == 32 {
                if root.menu == 4 && root.choice == 0 && (k == 64 || k == 128) {
                    root.slot = mod(root.slot + (k == 64 ? 9 : 1),10);
                } else {
                    root.choice = mod(root.choice + (k == 16 || k == 64 ? count - 1 : 1),count);
                }
                return;
            }
            if k != 256 {return;}
            if root.menu == 1 {root.show-menu([0,4,3,2][root.choice]);}
            else if root.menu == 2 {
                if root.choice == 0 {root.show-menu(1);} else {root.save-action(2,0);}
            } else if root.menu == 3 {
                if root.choice == 0 {root.size-index = mod(root.size-index+1,3);}
                if root.choice == 1 {root.position-index = mod(root.position-index+1,3);}
                if root.choice == 2 {root.opacity-index = mod(root.opacity-index+1,3);}
                if root.choice == 3 {root.show-menu(1);}
            } else if root.menu == 4 {
                if root.choice == 0 {root.slot = mod(root.slot+1,10);}
                else if root.choice == 3 {root.show-menu(1);}
                else {root.save-action(root.choice - 1,root.slot);}
            }
        }
        forward-focus: keys;
        changed search-open => { if !root.search-open { keys.focus(); } }
        changed dialog-kind => { if root.dialog-kind == "" { keys.focus(); } }
        callback system-back() -> bool;
        system-back => {
            if root.dialog-kind != "" { root.dialog-cancel(); keys.focus(); return true; }
            if root.settings { root.settings = false; root.persist(); keys.focus(); return true; }
            if root.confirm != 0 { root.confirm = 0; keys.focus(); return true; }
            if root.detail >= 0 { root.detail = -1; keys.focus(); return true; }
            if !root.running && root.search-open { root.search-open = false; keys.focus(); return true; }
            if !root.running && root.query != "" { root.query = ""; keys.focus(); return true; }
            if !root.running && !root.importing && root.tab != 0 { root.tab = 0; keys.focus(); return true; }
            if root.importing { root.cancel-import(); keys.focus(); return true; }
            if root.running { root.show-menu(root.menu == 1 ? 2 : 1); return true; }
            return false;
        }
        keys := FocusScope {
            key-pressed(e) => {
                if e.text == Key.Back {
                    if !e.repeat && root.system-back() {
                        return accept;
                    }
                    return reject;
                }
                return reject;
            }
        }
        callback pick();
        callback cloud(int);
        callback cancel-import();
        callback play(int,int);
        callback remove(int, bool);

        shell := LibraryShell {
            visible: !root.running; pad-mode: root.pad-mode;
            version-label: root.version-label;
            sync-state: root.sync-state;
            side: root.side; top-edge: root.top-edge; bottom-edge: root.edge;
            width: parent.width; height: parent.height;
            games: root.games; results: root.results;
            query <=> root.query; recent <=> root.recent; settings <=> root.settings; search-open <=> root.search-open;
            size-index <=> root.size-index; opacity-index <=> root.opacity-index; position-index <=> root.position-index;
            persist => {root.persist();}
            edit-text(i) => {root.edit-text(i);}
            tab <=> root.tab; detail <=> root.detail; confirm <=> root.confirm;
            status: root.status; busy: root.busy; importing: root.importing;
            slots: root.slots;
            dialog-kind <=> root.dialog-kind;
            dialog-title <=> root.dialog-title;
            dialog-detail <=> root.dialog-detail;
            dialog-backups: root.dialog-backups;
            dialog-f1 <=> root.dialog-f1;
            dialog-f2 <=> root.dialog-f2;
            dialog-f3 <=> root.dialog-f3;
            dialog-slot <=> root.dialog-slot;
            dialog-cancel => { root.dialog-cancel(); }
            dialog-submit(a, b, c) => { root.dialog-submit(a, b, c); }
            inspect(i) => { root.inspect(i); }
            source(i) => { return root.source(i); }
            launch(i,s) => { root.play(i,s); }
            change(i,c) => { root.change(i,c); }
            remove(i,e) => { root.remove(i,e); }
            cloud(i) => { root.cloud(i); }
            pick => { if root.importing { root.cancel-import(); } else if !root.busy { root.pick(); } }
        }
        if root.running: Rectangle {
            background: #0b0f18;
            Rectangle {
                x: root.wide ? root.side + 3 * root.unit : root.side;
                y: root.top-edge + (root.wide ? 0px : 62px);
                width: max(1px, parent.width - self.x * 2);
                height: max(1px, (root.wide ? root.pad-bottom - 52px : root.pad-top - 14px) - self.y);
                background: #05070b;
                if root.frame.width > 0: Image {
                    width: parent.width; height: parent.height;
                    source: root.frame; image-fit: contain; image-rendering: pixelated;
                }
                if (root.frame.width == 0 || root.waiting) && root.menu == 0: Text {
                    text: root.waiting ? "等待音频焦点" : "正在启动…";
                    color: #fafbff; font-size: 15px;
                    horizontal-alignment: center; vertical-alignment: center;
                }
            }
            if root.menu == 0: Rectangle {
                Rectangle {
                    x: root.side; y: root.top-edge + 4px;
                    width: root.wide ? max(116px, min(196px, 3 * root.unit - 10px)) : min(210px, root.pad-width - 108px);
                    height: 34px;
                    border-radius: 17px; background: #0B1221BF; border-width: 1px; border-color: Theme.border-subtle;
                    Text {
                        x: 10px; width: parent.width - 20px; height: parent.height;
                        text: root.status == "" ? "NES  ·  FCEUmm" : root.status;
                        color: Theme.status-info; font-weight: 750; font-size: root.wide ? 11.5px : 13px;
                        vertical-alignment: center; overflow: elide;
                    }
                }
                Rectangle {
                    x: parent.width - root.side - 90px; y: root.top-edge;
                    width: 90px; height: 42px; border-radius: 21px;
                    background: pause-hit.pressed ? #FF455E : #141E30D8;
                    border-width: 1px; border-color: Theme.border-strong;
                    Icon { x: 14px; width: 16px; height: 16px; name: "pause"; }
                    Text { x: 35px; width: 46px; height: parent.height; text: "暂停"; color: Theme.text-primary; font-size: 14px; font-weight: 750; vertical-alignment: center; }
                    pause-hit := TouchArea { clicked => { root.show-menu(1); } }
                }
                NesVirtualPad {
                    x: root.side; y: root.pad-top; width: root.pad-width;
                    height: root.pad-bottom - root.pad-top;
                    unit: root.unit; mask: root.mask;
                    pad-opacity: 0.5 + 0.25 * root.opacity-index;
                }
            }
            if root.menu > 0: Rectangle {
                background: Theme.scrim;
                sheet := Rectangle {
                    width: min(root.pad-width, 374px);
                    x: root.wide ? root.width - root.side - self.width : (root.width - self.width)/2;
                    height: root.wide ? max(248px, root.height - root.top-edge - root.edge) : 284px;
                    y: root.wide ? root.top-edge : (root.height - self.height)/2;
                    border-radius: 18px; border-width: 1px; border-color: Theme.border-subtle;
                    background: Theme.bg-surface;
                    drop-shadow-blur: 28px; drop-shadow-color: #00000088;
                }
                Rectangle {
                    x: sheet.x + (sheet.width - self.width)/2;
                    y: sheet.y + (sheet.height - self.height)/2;
                    width: min(sheet.width - 28px, 336px); height: 230px;
                    Text {
                        y: 0px; height: 36px; width: parent.width;
                        text: root.menu == 2 ? "保存并退出游戏？" : root.menu == 3 ? "虚拟按键" : root.menu == 4 ? "即时存档" : "游戏已暂停";
                        horizontal-alignment: center; color: #fafbff; font-size: 21px; font-weight: 800;
                    }
                    Text {
                        y: 36px; height: 26px; width: parent.width;
                        text: root.saving ? "正在处理…" : root.menu == 3 ? "点击切换，返回后自动保存" : root.notice == "" ? root.status : root.notice;
                        horizontal-alignment: center; color: #b5c8dd; font-size: 13px; overflow: elide;
                    }
                    if root.menu == 4: Rectangle {
                        y: 68px; height: 160px;
                        Action {
                            highlighted: root.pad-mode && root.choice == 0;
                            y: 0px;
                            label: "槽位  " + root.slot + ((root.slots.length == 10 && root.slots[root.slot]) ? "  ●     ›" : "  空     ›");
                            secondary: true;
                            clicked => { if !root.saving { root.slot = mod(root.slot + 1, 10); } }
                        }
                        Action {
                            highlighted: root.pad-mode && root.choice == 1;
                            x: 0px; y: 56px; width: (parent.width - 10px)/2; label: "保存";
                            clicked => { root.save-action(0, root.slot); }
                        }
                        Action {
                            highlighted: root.pad-mode && root.choice == 2;
                            x: (parent.width + 10px)/2; y: 56px; width: (parent.width - 10px)/2;
                            label: "读档"; secondary: true;
                            clicked => { root.save-action(1, root.slot); }
                        }
                        Action {
                            highlighted: root.pad-mode && root.choice == 3;
                            y: 112px; label: "返回暂停页"; secondary: true;
                            clicked => { root.show-menu(1); }
                        }
                    }
                    if root.menu != 4: Action {
                        highlighted: root.pad-mode && root.choice == 0;
                        y: 68px; label: root.menu == 2 ? "取消" : root.menu == 3 ? "大小  ·  " + (root.size-index == 0 ? "小" : root.size-index == 1 ? "中" : "大") : "继续游戏";
                        clicked => {
                            if root.menu == 3 { root.size-index = mod(root.size-index + 1, 3); }
                            else { root.show-menu(root.menu == 2 ? 1 : 0); }
                        }
                    }
                    if root.menu == 1: Action {
                        highlighted: root.pad-mode && root.choice == 1;
                        x: 0px; y: 124px; width: (parent.width - 10px)/2;
                        label: "存档 / 读档"; secondary: true;
                        clicked => { root.show-menu(4); }
                    }
                    if root.menu != 4: Action {
                        highlighted: root.pad-mode && root.choice == (root.menu == 1 ? 2 : 1);
                        x: root.menu == 1 ? (parent.width + 10px)/2 : 0px;
                        width: root.menu == 1 ? (parent.width - 10px)/2 : parent.width;
                        y: 124px; secondary: true;
                        label: root.menu == 3 ? "位置  ·  " + (root.position-index == 0 ? "低" : root.position-index == 1 ? "中" : "高") : root.menu == 2 ? "保存并退出" : "虚拟按键";
                        clicked => {
                            if root.menu == 3 { root.position-index = mod(root.position-index + 1, 3); }
                            else if root.menu == 2 { root.save-action(2,0); }
                            else { root.show-menu(3); }
                        }
                    }
                    if root.menu == 1: Action {
                        highlighted: root.pad-mode && root.choice == 3;
                        y: 180px; label: "退出游戏"; secondary: true;
                        clicked => { root.show-menu(2); }
                    }
                    if root.menu == 3: Action {
                        highlighted: root.pad-mode && root.choice == 2;
                        x: 0px; y: 180px; width: parent.width * 0.6;
                        label: "透明度  ·  " + (50 + 25 * root.opacity-index) + "%"; secondary: true;
                        clicked => { root.opacity-index = mod(root.opacity-index + 1, 3); }
                    }
                    if root.menu == 3: Action {
                        highlighted: root.pad-mode && root.choice == 3;
                        x: parent.width * 0.6 + 8px; y: 180px; width: parent.width * 0.4 - 8px;
                        label: "完成"; clicked => { root.show-menu(1); }
                    }
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    let host = session::Host::new(&app).expect("Android session");
    let lifecycle = host.clone();
    slint::android::init_with_event_listener(app, move |event| match event {
        PollEvent::Main(MainEvent::GainedFocus) => {
            lifecycle.foreground.store(true, Ordering::Release)
        }
        PollEvent::Main(MainEvent::LostFocus | MainEvent::Pause) => {
            if lifecycle.ready.load(Ordering::Acquire) {
                lifecycle.paused.store(true, Ordering::Release);
            }
            lifecycle.foreground.store(false, Ordering::Release)
        }
        PollEvent::Main(MainEvent::Destroy) => {
            lifecycle.destroyed.store(true, Ordering::Release);
            lifecycle.stop.store(true, Ordering::Release);
            lifecycle.dialog_reply.lock().unwrap().take();
        }
        _ => {}
    })
    .expect("initialize Android event loop");
    let window = StartupWindow::new().expect("create RetroBox window");
    let version = option_env!("RETROBOX_ANDROID_VERSION_NAME").unwrap_or(env!("CARGO_PKG_VERSION"));
    window.set_version_label(format!("{version}  ·  ARM64").into());
    events::bind(&window, &host);
    window.set_games(std::rc::Rc::new(slint::VecModel::<GameRow>::default()).into());
    use slint::ModelExt;
    // The view owns just an index mapping. Never reorder the recents or copy cover data.
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    let recent = Rc::new(Cell::new(false));
    let order = recent.clone();
    let sorted = window.get_games().sort_by(move |a, b| {
        let time = if order.get() {
            b.last.as_str().cmp(a.last.as_str())
        } else {
            std::cmp::Ordering::Equal
        };
        time.then_with(|| a.key.as_str().cmp(b.key.as_str()))
            .then_with(|| a.hash.as_str().cmp(b.hash.as_str()))
    });
    let filter = Rc::new(RefCell::new((false, String::new())));
    let rule = filter.clone();
    let rows = Rc::new(sorted.filter(move |g| {
        let (starred, q) = &*rule.borrow();
        (!*starred || g.favorite) && crate::library::matches_search(&g.key, &g.hash, q)
    }));
    window.set_results(rows.clone().into());
    let view = rows.clone();
    window.on_source(move |i| {
        if (i as usize) < view.row_count() {
            view.source_model()
                .unsorted_row(view.unfiltered_row(i as usize)) as i32
        } else {
            -1
        }
    });
    window.on_filter(move |fav, q, by_recent| {
        let next = (fav, q.trim().to_lowercase());
        let changed = *filter.borrow() != next;
        *filter.borrow_mut() = next;
        if recent.replace(by_recent) != by_recent {
            rows.source_model().reset();
        } else if changed {
            rows.reset();
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_dialog_cancel(move || {
        if let Some(w) = weak.upgrade() {
            w.set_dialog_kind("".into());
        }
        if let Some(tx) = control.dialog_reply.lock().unwrap().take() {
            let _ = tx.send(None);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_dialog_submit(move |a, b, c| {
        if let Some(w) = weak.upgrade() {
            w.set_dialog_kind("".into());
        }
        if let Some(tx) = control.dialog_reply.lock().unwrap().take() {
            let _ = tx.send(Some(vec![a.into(), b.into(), c.into()]));
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_edit_text(move |i| {
        let Some(w) = weak.upgrade() else { return };
        if i < 0 {
            w.set_search_open(true);
            return;
        }
        let Some(g) = w.get_games().row_data(i as usize) else {
            return;
        };
        catalog::submit(
            &control,
            &w,
            Command::Rename(i as usize, g.hash.to_string(), g.title.to_string()),
        );
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_persist(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(
                &control,
                &w,
                Command::Preferences([
                    w.get_size_index() as u8,
                    w.get_position_index() as u8,
                    w.get_opacity_index() as u8,
                    w.get_recent() as u8,
                ]),
            );
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_inspect(move |i| {
        if let Some(w) = weak.upgrade() {
            if let Some(game) = w.get_games().row_data(i as usize) {
                w.set_slots(Default::default());
                catalog::submit(&control, &w, Command::Inspect(game.hash.to_string()));
            }
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_change(move |i, cover| {
        if let Some(w) = weak.upgrade() {
            if let Some(g) = w.get_games().row_data(i as usize) {
                let hash = g.hash.to_string();
                catalog::submit(
                    &control,
                    &w,
                    if cover {
                        Command::Cover(i as usize, hash)
                    } else {
                        Command::Favorite(i as usize, hash, !g.favorite)
                    },
                );
            }
        }
    });
    catalog::submit(&host, &window, Command::Scan);
    let weak = window.as_weak();
    let control = host.clone();
    window.on_cloud(move |i| {
        if let Some(w) = weak.upgrade() {
            let target = if i < 0 {
                None
            } else {
                let Some(row) = w.get_games().row_data(i as usize) else {
                    return;
                };
                Some((row.hash.to_string(), row.title.to_string()))
            };
            catalog::submit(&control, &w, Command::Cloud(target));
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pick(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::Import);
        }
    });
    let control = host.clone();
    window.on_cancel_import(move || control.cancel.store(true, Ordering::Release));
    let weak = window.as_weak();
    let control = host.clone();
    window.on_remove(move |i, erase| {
        if let Some(w) = weak.upgrade() {
            if let Some(game) = w.get_games().row_data(i as usize) {
                catalog::submit(
                    &control,
                    &w,
                    if erase {
                        Command::Erase(game.hash.to_string())
                    } else {
                        Command::Remove(i as usize, game.hash.to_string())
                    },
                );
            }
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_play(move |i, slot| {
        if let Some(w) = weak.upgrade() {
            if w.get_busy() || w.get_running() {
                return;
            }
            let Some(game) = w.get_games().row_data(i as usize) else {
                return;
            };
            match control.start(weak.clone(), game.hash.to_string(), i as usize, slot) {
                Ok(()) => {
                    w.set_notice("".into());
                    w.set_menu(0);
                    w.set_running(true);
                    w.set_status("正在启动…".into());
                }
                Err(e) => w.set_status(e.into()),
            }
        }
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_save_action(move |op, slot| {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() || w.get_saving() || !(0..=9).contains(&slot) {
            return;
        }
        let command = match op {
            0 => progress::Command::Save(slot as u32),
            1 => progress::Command::Load(slot as u32),
            2 => progress::Command::Exit,
            _ => return,
        };
        w.set_saving(true);
        *control.operation.lock().unwrap() = Some(command);
    });
    window.run().expect("run RetroBox event loop");
    host.destroyed.store(true, Ordering::Release);
    host.stop.store(true, Ordering::Release);
    host.dialog_reply.lock().unwrap().take();
}

// The instrumentation runner invokes this on its test thread, never the UI thread.
#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_CredentialBridgeInstrumentedTest_nativeRoundTrip(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
    context: jni::objects::JObject<'_>,
) -> jni::sys::jboolean {
    use retrobox_platform::{
        android::credentials::AndroidKeystoreStore, credentials::CredentialStore,
    };
    let Ok(store) = AndroidKeystoreStore::from_vm_and_context(&mut env, &context) else {
        return jni::sys::JNI_FALSE;
    };
    let key = "a0-jni-test";
    let ok = store.set(key, "round-trip").is_ok()
        && matches!(store.get(key), Ok(Some(s)) if s == "round-trip");
    (store.delete(key).is_ok() && ok && matches!(store.get(key), Ok(None))).into()
}
