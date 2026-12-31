#[path = "catalog.rs"]
mod catalog;
#[cfg(debug_assertions)]
#[path = "checks.rs"]
mod checks;
#[path = "cloud.rs"]
mod cloud;
#[path = "events.rs"]
mod events;
#[path = "netplay.rs"]
mod netplay;
#[path = "progress.rs"]
mod progress;
#[path = "session.rs"]
pub(crate) mod session;
use catalog::Command;
use retrobox_video::graphics::{Picture, Profiles};
use slint::Model;
use slint::{
    android::android_activity::{MainEvent, PollEvent},
    ComponentHandle,
};
use std::sync::{atomic::Ordering, mpsc, Arc, Mutex};

slint::slint! {
    #[edition = "1.19"]
    import { LibraryShell, GameRow, PlatformStat, BiosRow } from "./src/library_shell.slint";
    import { Icon } from "../retrobox-ui/ui/components/icon.slint";
    import { Theme } from "../retrobox-ui/ui/theme.slint";
    import { PillButton } from "../retrobox-ui/ui/components/pill_button.slint";
    import { NesVirtualPad, MobilePadControl } from "../retrobox-ui/ui/components/virtual_pad.slint";
    import { CoreOptionsOverlay } from "../retrobox-ui/ui/pages/core_options_overlay.slint";
    import { WiiuModsOverlay } from "../retrobox-ui/ui/pages/wiiu_mods_overlay.slint";
    import { GfxOverlay } from "../retrobox-ui/ui/pages/gfx_overlay.slint";
    import { NetplayRoomOverlay } from "../retrobox-ui/ui/pages/netplay_room_overlay.slint";
    import { NetplayHudOverlay } from "../retrobox-ui/ui/pages/netplay_hud_overlay.slint";
    import { LaunchExitOverlay } from "../retrobox-ui/ui/pages/launch_exit_overlay.slint";
    import { UiText } from "../retrobox-ui/ui/state/helpers.slint";
    import { MobileInputOverlay, GamepadDeviceRow, PadActionRow } from "./src/mobile_input_overlay.slint";
    import {
        CoreOptionItem, WiiuModItem, PairedDeviceItem, LibraryGame, NetplayRequestItem, NetplaySeatInfo,
        NetplayRoomCard, NetplayRecommendGame,
    } from "../retrobox-ui/ui/models.slint";
    export { PairedDeviceItem }
    component DangerPill inherits Rectangle {
        in property <string> label;
        in property <bool> highlighted;
        callback clicked();
        height: 44px;
        border-radius: Theme.radius-chip;
        border-width: highlighted ? 2px : 1px;
        border-color: highlighted ? Theme.focus-ring : #FB7185;
        background: hit.pressed ? #991B1B : #7F1D1D;
        Text {
            text: root.label; font-size: 14.5px; font-weight: 700;
            color: white; horizontal-alignment: center; vertical-alignment: center;
        }
        hit := TouchArea { clicked => { root.clicked(); } }
    }
    export component StartupWindow inherits Window {
        background: @linear-gradient(168deg,#162e50,Theme.bg-elevated 45%,Theme.bg-canvas);
        in property <string> ui-font;
        default-font-family: root.ui-font;
        in property <string> version-label: "0.3.1  ·  ARM64";
        in property <int> sync-state: 0;
        in property <image> frame;
        in property <string> status;
        in-out property <bool> perf-enabled: true;
        in-out property <bool> reduce-motion: false;
        changed reduce-motion => { Theme.reduce-motion = self.reduce-motion; }
        in property <[PairedDeviceItem]> paired-devices: [];
        in-out property <string> selected-paired-device-id: "";
        in property <bool> paired-devices-probing: false;
        in-out property <string> transition-mode: "";
        in-out property <string> transition-title: "";
        in-out property <string> transition-platform: "";
        in-out property <color> transition-art-color: #3A4B62;
        in-out property <image> transition-cover;
        in-out property <image> transition-backdrop;
        in-out property <string> transition-core-name: "";
        in-out property <string> transition-phase: "";
        in-out property <string> transition-detail: "";
        in-out property <int> transition-step: 0;
        in-out property <int> transition-progress: -1;
        callback sync-action(string);
        callback refresh-paired-devices();
        callback remove-paired-device(string);
        in property <int> perf-tone: 0;
        in property <string> perf-fps: "-- FPS";
        in property <string> perf-platform: "";
        in property <string> perf-res: "";
        in property <string> perf-cpu: "";
        in property <string> perf-gpu: "";
        in property <string> perf-power: "";
        in property <int> perf-netplay-rtt-ms: -1;
        in property <bool> perf-thermal-warn: false;
        in property <bool> perf-power-charging: false;
        in property <bool> running;
        in property <bool> busy;
        in property <bool> importing;
        in property <[GameRow]> games;
        in property <[int]> home-indices;
        in property <[GameRow]> results;
        in property <[PlatformStat]> platform-cards;
        in property <[PlatformStat]> platform-chips;
        in-out property <bool> recent;
        in-out property <bool> cover-auto: true;
        in-out property <bool> landscape: true;
        in-out property <bool> is-english: false;
        in property <string> bios-summary;
        in property <[BiosRow]> bios-rows;
        in property <int> bios-ok-req: 0;
        in property <int> bios-total-req: 0;
        in-out property <int> arcade-core: 0;
        in-out property <string> selected-platform: "";
        in-out property <string> query;
        in-out property <bool> settings;
        in-out property <bool> search-open;
        callback filter(bool,string,string,bool);
        callback edit-text(int);
        callback persist();
        callback toggle-landscape();
        callback import-folder();
        callback import-bios();
        callback refresh-covers();
        in-out property <int> bios-filter-mode: 0;
        callback cycle-bios-filter(int);
        callback clean-library();
        callback remove-all-covers();
        callback remove-all-games();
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
        changed tab => {
            root.filter(root.tab == 3, root.selected-platform, root.query, root.recent);
            if root.tab == 2 { root.netplay-enter-tab(); }
        }
        changed selected-platform => { root.filter(root.tab == 3, root.selected-platform, root.query, root.recent); }
        changed query => { root.filter(root.tab == 3, root.selected-platform, root.query, root.recent); }
        changed recent => { root.filter(root.tab == 3, root.selected-platform, root.query, root.recent); }
        in property <[bool]> slots;
        callback inspect(int);
        callback source(int) -> int;
        callback sync-visible-covers(int, int);
        callback change(int,bool);
        in-out property <int> tab;
        in-out property <int> detail: -1;
        in-out property <int> confirm;
        in property <int> mask;
        in property <int> lx;
        in property <int> ly;
        in property <int> rx;
        in property <int> ry;
        in-out property <bool> analog-active: true;
        in-out property <bool> touch-screen: false;
        in-out property <string> screen-mode: "";
        in-out property <bool> can-savestate: true;
        in property <bool> waiting;
        in-out property <int> menu: 0;
        in-out property <int> size-index: 1;
        in-out property <int> position-index: 0;
        in-out property <int> opacity-index: 1;
        in-out property <bool> fullscreen-overlay: true;
        in-out property <bool> avoid-cutout: false;
        in-out property <bool> auto-hide-pad: true;
        in-out property <int> screen-fill-mode: 0;
        in-out property <bool> floating-stick: true;
        in-out property <bool> claw-shoulders: false;
        in-out property <bool> chord-bridge: true;
        in-out property <int> diagonal-bias: 1;
        in-out property <bool> idle-fade: true;
        in-out property <int> haptic-level: 1;
        in-out property <int> pad-theme: 1;
        in-out property <[MobilePadControl]> pad-controls;
        in-out property <bool> pad-idle-faded: false;
        in-out property <bool> hardware-pad-present: false;
        out property <bool> pad-visible: (!root.auto-hide-pad || !root.hardware-pad-present) || root.menu == 9;
        in-out property <int> pad-editor-group: 0;
        in-out property <string> pad-editor-group-label: "";
        in-out property <int> pad-editor-scale-pct: 100;
        in-out property <int> pad-editor-opacity-pct: 100;
        in-out property <bool> pad-editor-hidden: false;
        in-out property <int> prompt-style: 0;
        in-out property <int> deadzone-pct: 15;
        in-out property <bool> ps-swap: false;
        in-out property <bool> rumble-enabled: true;
        in-out property <bool> motion-enabled: true;
        in-out property <bool> stick-motion: true;
        out property <string> key-prompt-style: root.prompt-style == 1 ? "xbox" : root.prompt-style == 2 ? "ps" : root.prompt-style == 3 ? "switch" : "auto";
        in-out property <bool> input-capturing: false;
        in property <string> input-scope-label: "NES";
        in property <string> input-scope-summary: "";
        in property <bool> input-scope-is-ps: false;
        in property <[GamepadDeviceRow]> input-devices;
        in property <[PadActionRow]> input-actions;
        in-out property <string> input-cap-action: "";
        in-out property <string> input-cap-label: "";
        in-out property <int> pad-layout: 0;
        // 独立非对称安全区：挖孔仅避让有挖孔那一侧，绝不对称浪费另一侧宽度
        out property <length> inset-left: max(12px, root.safe-area-insets.left);
        out property <length> inset-right: max(12px, root.safe-area-insets.right);
        out property <length> inset-top: root.wide ? max(10px, root.safe-area-insets.top) : max(14px, root.safe-area-insets.top);
        out property <length> inset-bottom: max(12px, root.safe-area-insets.bottom);
        out property <length> side: max(root.inset-left, root.inset-right);
        out property <length> pad-width: max(1px, root.width - root.inset-left - root.inset-right);
        private property <length> edge: root.inset-bottom;
        private property <length> top-edge: root.inset-top;
        out property <bool> wide: root.width > root.height;
        private property <length> pad-extra: root.pad-layout > 0 ? 42px : 0px;
        out property <length> unit: max(1px, min(44px + 6px * size-index, pad-width / 5.8, (root.height - edge - top-edge - 110px - pad-extra) / 3));
        out property <length> pad-bottom: root.height - root.inset-bottom;
        out property <length> pad-top: max(top-edge + 52px, pad-bottom - 54px - 3 * unit - pad-extra - position-index * 18px);
        private property <length> reserve-side: max(18px, max(root.inset-left, root.inset-right)) + 3 * root.unit;
        private property <length> portrait-view-h: max(180px, (root.height - root.inset-top - root.inset-bottom) * 0.48);
        out property <length> view-x: root.wide
            ? (root.fullscreen-overlay ? (root.avoid-cutout ? root.inset-left : 0px) : self.reserve-side)
            : (root.avoid-cutout ? root.inset-left : 0px);
        out property <length> view-y: root.wide
            ? (root.fullscreen-overlay ? 0px : root.top-edge)
            : root.inset-top;
        out property <length> view-w: max(1px, root.wide
            ? (root.fullscreen-overlay ? (root.avoid-cutout ? root.width - root.inset-left - root.inset-right : root.width) : (root.width - root.view-x * 2))
            : (root.avoid-cutout ? root.width - root.inset-left - root.inset-right : root.width));
        out property <length> view-h: max(1px, root.wide
            ? (root.fullscreen-overlay ? root.height : (root.pad-bottom - root.top-edge))
            : self.portrait-view-h);
        out property <float> pad-canvas-w: root.width / 1px;
        out property <float> pad-canvas-h: root.height / 1px;
        out property <float> inset-left-val: root.inset-left / 1px;
        out property <float> inset-right-val: root.inset-right / 1px;
        out property <float> inset-top-val: root.inset-top / 1px;
        out property <float> inset-bottom-val: root.inset-bottom / 1px;
        out property <float> view-x-val: root.view-x / 1px;
        out property <float> view-y-val: root.view-y / 1px;
        out property <float> view-w-val: root.view-w / 1px;
        out property <float> view-h-val: root.view-h / 1px;
        out property <float> portrait-pad-top-val: (root.view-y + root.view-h + 44px) / 1px;
        in property <string> notice;
        in property <bool> saving;
        private property <int> slot: 0;
        in property <[CoreOptionItem]> core-options;
        in property <int> core-opt-total: 0;
        in-out property <string> core-opt-cat: "all";
        in-out property <string> core-opt-query;
        in-out property <bool> core-opt-editing: false;
        in property <[string]> gfx-values;
        in property <string> gfx-info;
        in-out property <int> gfx-index: 0;
        in-out property <bool> gfx-original: false;
        in property <image> gfx-preview;
        in property <float> gfx-canvas-w: 360;
        in property <float> gfx-canvas-h: 240;
        in property <float> gfx-display-w: 360;
        in property <float> gfx-display-h: 240;
        in property <bool> gfx-nearest: true;
        in-out property <length> gfx-scroll-y: 0px;
        in property <string> gfx-platform: "";
        in property <bool> running-nearest: true;
        in property <float> frame-display-w: 0;
        in property <float> frame-display-h: 0;
        in property <int> frame-clip-x: 0;
        in property <int> frame-clip-y: 0;
        in property <int> frame-clip-w: 0;
        in property <int> frame-clip-h: 0;
        in-out property <int> fast-forward: 1;
        in-out property <int> audio-volume: 100;
        in-out property <bool> audio-muted: false;
        in-out property <bool> psv-rear-touch: false;
        in-out property <int> disc-index: 0;
        in-out property <int> disc-total: 0;
        in-out property <int> active-index: -1;
        in-out property <string> active-platform;
        in-out property <string> active-hash;
        in-out property <string> active-title;
        // ── 局域网联机房间与对局状态 ──
        in-out property <bool> netplay-open: false;
        in-out property <bool> netplay-in-match: false;
        in-out property <bool> netplay-text-editing: false;
        in-out property <string> netplay-subview: "hub";
        in-out property <string> netplay-role: "host";
        in-out property <[NetplayRoomCard]> netplay-nearby: [];
        in-out property <[NetplayRecommendGame]> netplay-recommended: [];
        in-out property <bool> netplay-searching: false;
        in-out property <bool> netplay-public: false;
        in-out property <bool> netplay-connecting: false;
        in-out property <bool> netplay-needs-game: false;
        callback netplay-enter-tab();
        callback netplay-open-create();
        callback netplay-scan-qr();
        callback netplay-quick-join(string, string);
        callback netplay-select-recommended(string);
        callback netplay-refresh-rooms();
        in-out property <string> netplay-required-platform: "";
        in-out property <string> netplay-arcade-label: "";
        in-out property <string> netplay-next-core: "";
        callback netplay-switch-arcade();
        callback netplay-find-game(string, string, string);
        in-out property <bool> netplay-active: false;
        in-out property <string> netplay-phase: "idle";
        in-out property <bool> netplay-in-single-player: false;
        in-out property <LibraryGame> netplay-game;
        in-out property <bool> netplay-game-supported: false;
        in-out property <string> netplay-rom-sha-short: "";
        in-out property <string> netplay-rom-path-hint: "";
        in-out property <string> netplay-nickname: "Player";
        in-out property <[string]> netplay-interfaces: [];
        in-out property <int> netplay-iface-index: 0;
        in-out property <int> netplay-delay-frames: 2;
        in-out property <string> netplay-host-endpoint: "";
        in-out property <string> netplay-host-fingerprint: "";
        in-out property <string> netplay-invite-code: "";
        in-out property <int> netplay-invite-seconds-left: 0;
        in-out property <image> netplay-invite-qr;
        in-out property <string> netplay-join-mode: "invite";
        in-out property <string> netplay-join-invite-input: "";
        in-out property <string> netplay-join-addr-input: "";
        in-out property <string> netplay-join-fp-input: "";
        in-out property <string> netplay-sas-code: "";
        in-out property <bool> netplay-compat-checked: false;
        in-out property <bool> netplay-compat-ok: false;
        in-out property <string> netplay-compat-diffs: "";
        in-out property <string> netplay-local-match-label: "";
        in-out property <[NetplaySeatInfo]> netplay-seats: [];
        in-out property <[NetplayRequestItem]> netplay-pending-requests: [];
        in-out property <string> netplay-probe-status: "idle";
        in-out property <string> netplay-probe-summary: "";
        in-out property <bool> netplay-probe-warning: false;
        in-out property <int> netplay-test-flash-seat: -1;
        in-out property <bool> netplay-local-ready: false;
        in-out property <bool> netplay-can-ready: false;
        in-out property <bool> netplay-can-start: false;
        in-out property <string> netplay-error-message: "";
        in-out property <bool> netplay-hud-enabled: true;
        in-out property <int> netplay-epoch: 1;
        in-out property <int> netplay-assigned-seat: 0;
        in-out property <int> netplay-verified-frame: -1;
        in-out property <int> netplay-executed-frame: -1;
        in-out property <int> netplay-wait-count: 0;
        in-out property <int> netplay-max-stall-ms: 0;
        in-out property <int> netplay-audio-underruns: 0;
        in-out property <bool> netplay-waiting-notice: false;
        in-out property <bool> netplay-stall-warning: false;
        in-out property <bool> netplay-desynced: false;
        in-out property <int> netplay-desync-frame: -1;
        in-out property <bool> netplay-has-trace: false;
        in-out property <int> netplay-resume-delay: 2;
        in-out property <string> netplay-hud-summary: "";
        callback open-netplay-join();
        callback open-netplay-for-detail(int);
        callback netplay-switch-role(string);
        callback netplay-cycle-iface(int);
        callback netplay-step-delay(int);
        callback netplay-create-room();
        callback netplay-refresh-invite();
        callback netplay-revoke-invite();
        callback netplay-copy-invite();
        callback netplay-copy-endpoint();
        callback netplay-paste-clipboard();
        callback netplay-approve-request(int);
        callback netplay-reject-request(int);
        callback netplay-join-room();
        callback netplay-pick-local-rom();
        callback netplay-test-input();
        callback netplay-swap-seats();
        callback netplay-toggle-ready();
        callback netplay-run-probe();
        callback netplay-start-match();
        callback netplay-leave-room();
        callback netplay-exit-single-player-first();
        callback netplay-request-pause();
        callback netplay-request-resume(int);
        callback netplay-request-rematch();
        callback netplay-export-trace();
        callback netplay-toggle-hud();
        callback netplay-open-room();
        callback netplay-tick();
        callback save-action(int, int);
        callback cycle-screen-mode();
        callback cycle-speed();
        callback step-volume(int);
        callback toggle-mute();
        callback toggle-psv-rear-touch();
        callback restart-game();
        callback take-screenshot();
        callback capture-cover();
        callback cycle-disc();
        callback open-core-options();
        callback step-core-option(string, int);
        callback reset-core-options();
        callback filter-core-options(string, string);
        in property <string> wiiu-mods-game-title: "";
        in property <bool> wiiu-mods-in-session: false;
        in-out property <bool> wiiu-mods-loading: false;
        in property <[WiiuModItem]> wiiu-mods: [];
        in property <string> wiiu-mods-session-summary: "";
        in property <string> wiiu-mods-conflict-summary: "";
        in property <string> wiiu-mods-jpja-hint: "";
        in-out property <int> wiiu-mods-selected: 0;
        callback open-wiiu-mods(int);
        callback close-wiiu-mods();
        callback toggle-wiiu-mod(string);
        callback move-wiiu-mod(string, int);
        callback rescan-wiiu-mods();
        callback open-gfx(int);
        callback graphics(int, int);
        callback adjust-graphics(int, int);
        callback viewport-resized(float, float);
        callback open-input-mapper(string);
        callback close-input-mapper();
        callback cycle-input-scope(int);
        callback step-device-port(int, int);
        callback refresh-input-devices();
        callback start-input-capture(string, string);
        callback cancel-input-capture();
        callback capture-pad-input(int, int);
        callback reset-input-scope();
        callback test-rumble(int);
        callback recenter-motion();
        callback sync-pad-layout();
        callback enter-pad-editor();
        callback pad-editor-select-group(int);
        callback pad-editor-pick-point(float, float);
        callback pad-editor-drag-group(float, float);
        callback pad-editor-step-scale(int);
        callback pad-editor-step-opacity(int);
        callback pad-editor-toggle-hidden();
        callback pad-editor-reset();
        callback pad-editor-save(bool);
        changed gfx-original => { if root.menu == 6 { root.graphics(13, root.gfx-original ? 1 : 0); } }
        changed view-w => { root.viewport-resized(root.view-w / 1px, root.view-h / 1px); if root.running { root.sync-pad-layout(); } }
        changed view-h => { root.viewport-resized(root.view-w / 1px, root.view-h / 1px); if root.running { root.sync-pad-layout(); } }
        changed pad-canvas-w => { if root.running { root.sync-pad-layout(); } }
        changed pad-canvas-h => { if root.running { root.sync-pad-layout(); } }
        changed size-index => { if root.running { root.sync-pad-layout(); } }
        changed position-index => { if root.running { root.sync-pad-layout(); } }
        changed claw-shoulders => { if root.running { root.sync-pad-layout(); } }
        changed screen-fill-mode => { root.persist(); }
        changed fullscreen-overlay => { root.persist(); }
        changed avoid-cutout => { root.persist(); }
        changed pad-theme => { root.persist(); }
        changed floating-stick => { root.persist(); }
        changed chord-bridge => { root.persist(); }
        changed haptic-level => { root.persist(); }
        changed idle-fade => { root.persist(); }
        changed auto-hide-pad => { root.persist(); if root.running { root.sync-pad-layout(); } }
        changed diagonal-bias => { root.persist(); }
        callback raw(int, int, float, float);
        callback pause-game(bool);
        function show-menu(next: int) {
            if root.saving { return; }
            if root.netplay-in-match && next == 1 {
                if root.netplay-phase == "running" {
                    root.netplay-request-pause();
                }
            }
            if root.menu == 3 && next != 3 {root.persist();}
            root.menu = next;
            root.pause-game(next != 0);
        }
        in-out property <bool> pad-mode;
        private property <int> choice;
        in-out property <int> held-direction;
        private property <bool> repeating;
        changed menu => { root.choice = 0; root.held-direction = 0; if root.menu != 5 { keys.focus(); } }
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
            if root.menu == 8 {
                if k == 1 { root.close-wiiu-mods(); return; }
                let mod-n = root.wiiu-mods.length;
                if mod-n == 0 { return; }
                if k == 16 || k == 32 {
                    root.wiiu-mods-selected = mod(root.wiiu-mods-selected + (k == 16 ? mod-n - 1 : 1), mod-n);
                } else if k == 64 || k == 128 {
                    root.move-wiiu-mod(root.wiiu-mods[root.wiiu-mods-selected].id, k == 64 ? -1 : 1);
                } else if k == 256 {
                    root.toggle-wiiu-mod(root.wiiu-mods[root.wiiu-mods-selected].id);
                }
                return;
            }
            if root.menu == 7 {
                if k == 1 {
                    if root.input-capturing { root.cancel-input-capture(); }
                    else { root.close-input-mapper(); }
                }
                return;
            }
            if root.menu == 6 {
                if k == 1 { root.graphics(12, 0); return; }
                if k == 1024 || k == 512 { root.gfx-original = !root.gfx-original; return; }
                if k == 8192 { root.graphics(11, 0); return; }
                let gfx-n = root.gfx-values.length;
                if gfx-n == 0 { return; }
                if k == 16 || k == 32 {
                    root.gfx-index = mod(root.gfx-index + (k == 16 ? gfx-n - 1 : 1), gfx-n);
                    return;
                }
                if (k == 64 || k == 128) && root.gfx-index < gfx-n {
                    root.adjust-graphics(root.gfx-index, k == 64 ? -1 : 1);
                    return;
                }
                if k == 256 && root.gfx-index < gfx-n {
                    root.adjust-graphics(root.gfx-index, root.gfx-index == gfx-n - 1 ? 0 : 1);
                }
                return;
            }
            if !root.running {shell.navigate(k);return;}
            if root.saving {return;}
            if root.menu == 0 {
                if k == 8192 || (k == 4096 && root.pad-layout == 0) {root.show-menu(1);}
                return;
            }
            if k == 1 {
                if root.menu == 9 { root.pad-editor-save(false); return; }
                root.show-menu(root.menu == 1 ? 0 : 1);
                return;
            }
            if root.menu == 5 {
                if k == 2048 || k == 4096 {
                    if root.active-platform == "wiiu" {
                        root.core-opt-cat = k == 4096
                            ? (root.core-opt-cat == "all" ? "packs" : root.core-opt-cat == "packs" ? "video" : root.core-opt-cat == "video" ? "audio" : root.core-opt-cat == "audio" ? "input" : root.core-opt-cat == "input" ? "system" : "all")
                            : (root.core-opt-cat == "all" ? "system" : root.core-opt-cat == "system" ? "input" : root.core-opt-cat == "input" ? "audio" : root.core-opt-cat == "audio" ? "video" : root.core-opt-cat == "video" ? "packs" : "all");
                    } else {
                        root.core-opt-cat = k == 4096
                            ? (root.core-opt-cat == "all" ? "video" : root.core-opt-cat == "video" ? "audio" : root.core-opt-cat == "audio" ? "input" : root.core-opt-cat == "input" ? "system" : "all")
                            : (root.core-opt-cat == "all" ? "system" : root.core-opt-cat == "system" ? "input" : root.core-opt-cat == "input" ? "audio" : root.core-opt-cat == "audio" ? "video" : "all");
                    }
                    root.choice = 0;
                    root.filter-core-options(root.core-opt-cat, root.core-opt-query);
                    return;
                }
                let opt-n = root.core-options.length;
                if opt-n == 0 { return; }
                if k == 16 || k == 32 {
                    root.choice = mod(root.choice + (k == 16 ? opt-n - 1 : 1), opt-n);
                    return;
                }
                if (k == 64 || k == 128 || k == 256) && root.choice < opt-n {
                    root.step-core-option(root.core-options[root.choice].key, k == 64 ? -1 : 1);
                }
                return;
            }
            let has-extra = root.disc-total > 1 || root.active-platform == "psv" || root.active-platform == "wiiu";
            let count = root.menu == 1 ? (has-extra ? 12 : 11) : (root.menu == 2 ? 3 : (root.menu == 3 ? 5 : 4));
            if k == 64 || k == 128 || k == 16 || k == 32 {
                if root.menu == 4 && root.choice == 0 && (k == 64 || k == 128) {
                    root.slot = mod(root.slot + (k == 64 ? 9 : 1),10);
                } else if root.menu == 1 && root.choice == 5 && (k == 64 || k == 128) {
                    root.step-volume(k == 64 ? -10 : 10);
                } else {
                    root.choice = mod(root.choice + (k == 16 || k == 64 ? count - 1 : 1),count);
                }
                return;
            }
            if k != 256 {return;}
            if root.menu == 1 {
                if root.choice == 0 { root.show-menu(0); }
                else if root.choice == 1 { if root.can-savestate { root.show-menu(4); } }
                else if root.choice == 2 { root.show-menu(3); }
                else if root.choice == 3 { root.open-core-options(); }
                else if root.choice == 4 { root.open-gfx(-1); }
                else if root.choice == 5 { root.toggle-mute(); }
                else if root.choice == 6 { root.cycle-speed(); }
                else if root.choice == 7 { root.take-screenshot(); }
                else if root.choice == 8 { root.capture-cover(); }
                else if root.choice == 9 { root.restart-game(); }
                else if has-extra && root.choice == 10 {
                    if root.disc-total > 1 { root.cycle-disc(); }
                    else if root.active-platform == "wiiu" { root.open-wiiu-mods(-1); }
                    else { root.toggle-psv-rear-touch(); }
                }
                else { root.show-menu(2); }
            } else if root.menu == 2 {
                if root.choice == 0 {root.show-menu(1);}
                else if root.choice == 1 {root.save-action(2,0);}
                else {root.save-action(4,0);}
            } else if root.menu == 3 {
                if root.choice == 0 { root.enter-pad-editor(); }
                else if root.choice == 1 { root.screen-fill-mode = mod(root.screen-fill-mode + 1, 4); }
                else if root.choice == 2 { root.pad-theme = mod(root.pad-theme + 1, 3); }
                else if root.choice == 3 { root.claw-shoulders = !root.claw-shoulders; }
                else { root.open-input-mapper(root.active-platform); }
            } else if root.menu == 4 {
                if root.choice == 0 {root.slot = mod(root.slot+1,10);}
                else if root.choice == 3 {root.show-menu(1);}
                else {root.save-action(root.choice - 1,root.slot);}
            }
        }
        forward-focus: keys;
        changed search-open => { if !root.search-open { keys.focus(); } }
        changed dialog-kind => { if root.dialog-kind == "" { keys.focus(); } }
        changed netplay-open => { if !root.netplay-open { keys.focus(); } }
        Timer {
            running: root.netplay-active;
            interval: root.netplay-in-match ? 16ms : 200ms;
            triggered => { root.netplay-tick(); }
        }
        callback system-back() -> bool;
        system-back => {
            if root.netplay-open { root.netplay-open = false; keys.focus(); return true; }
            if root.dialog-kind != "" { root.dialog-cancel(); keys.focus(); return true; }
            if root.menu == 9 { root.pad-editor-save(false); keys.focus(); return true; }
            if root.menu == 8 { root.close-wiiu-mods(); keys.focus(); return true; }
            if root.menu == 7 {
                if root.input-capturing { root.cancel-input-capture(); }
                else { root.close-input-mapper(); }
                keys.focus(); return true;
            }
            if root.menu == 6 { root.graphics(12, 0); keys.focus(); return true; }
            if root.menu == 5 && root.core-opt-editing { keys.focus(); return true; }
            if root.settings { root.settings = false; root.persist(); keys.focus(); return true; }
            if root.confirm != 0 { root.confirm = 0; keys.focus(); return true; }
            if root.detail >= 0 { root.detail = -1; keys.focus(); return true; }
            if !root.running && root.tab != 2 && root.search-open { root.search-open = false; keys.focus(); return true; }
            if !root.running && root.tab != 2 && root.query != "" { root.query = ""; keys.focus(); return true; }
            if !root.running && !root.importing && root.tab != 0 {
                if root.tab == 2 && root.netplay-text-editing { keys.focus(); return true; }
                if root.tab == 2 && root.netplay-subview == "create" && !root.netplay-active && !root.netplay-connecting {
                    root.netplay-subview = "hub"; root.netplay-refresh-rooms(); keys.focus(); return true;
                }
                root.tab = 0; keys.focus(); return true;
            }
            if root.importing { root.cancel-import(); keys.focus(); return true; }
            if root.running { root.show-menu(root.menu == 5 || root.menu == 3 || root.menu == 4 ? 1 : root.menu == 1 ? 2 : 1); keys.focus(); return true; }
            return false;
        }
        callback pick();
        callback cloud(int);
        callback cancel-import();
        callback play(int,int);
        callback remove(int, bool);

        keys := FocusScope {
            width: parent.width;
            height: parent.height;
            key-pressed(e) => {
                if e.text == Key.Back {
                    if !e.repeat && root.system-back() {
                        return accept;
                    }
                    return reject;
                }
                return reject;
            }
        shell := LibraryShell {
            visible: !root.running && root.menu != 6 && root.menu != 7 && root.menu != 8; pad-mode: root.pad-mode;
            version-label: root.version-label;
            sync-state: root.sync-state;
            side: root.side; top-edge: root.top-edge; bottom-edge: root.edge;
            width: parent.width; height: parent.height;
            games: root.games; home-indices: root.home-indices; results: root.results;
            platform-cards: root.platform-cards;
            platform-chips: root.platform-chips;
            query <=> root.query; recent <=> root.recent; cover-auto <=> root.cover-auto;
            landscape <=> root.landscape; is-english <=> root.is-english; selected-platform <=> root.selected-platform;
            bios-summary: root.bios-summary;
            bios-rows: root.bios-rows;
            bios-ok-req: root.bios-ok-req;
            bios-total-req: root.bios-total-req;
            audio-volume: root.audio-volume;
            audio-muted: root.audio-muted;
            bios-filter-mode <=> root.bios-filter-mode;
            arcade-core <=> root.arcade-core;
            prompt-style <=> root.prompt-style;
            deadzone-pct <=> root.deadzone-pct;
            ps-swap <=> root.ps-swap;
            rumble-enabled <=> root.rumble-enabled;
            motion-enabled <=> root.motion-enabled;
            stick-motion <=> root.stick-motion;
            perf-enabled <=> root.perf-enabled;
            reduce-motion <=> root.reduce-motion;
            paired-devices: root.paired-devices;
            selected-paired-device-id <=> root.selected-paired-device-id;
            paired-devices-probing: root.paired-devices-probing;
            settings <=> root.settings; search-open <=> root.search-open;
            size-index <=> root.size-index; opacity-index <=> root.opacity-index; position-index <=> root.position-index;
            fullscreen-overlay <=> root.fullscreen-overlay;
            avoid-cutout <=> root.avoid-cutout;
            auto-hide-pad <=> root.auto-hide-pad;
            screen-fill-mode <=> root.screen-fill-mode;
            floating-stick <=> root.floating-stick;
            claw-shoulders <=> root.claw-shoulders;
            chord-bridge <=> root.chord-bridge;
            diagonal-bias <=> root.diagonal-bias;
            idle-fade <=> root.idle-fade;
            haptic-level <=> root.haptic-level;
            pad-theme <=> root.pad-theme;
            persist => {root.persist();}
            toggle-landscape => {root.toggle-landscape();}
            cancel-import => {root.cancel-import();}
            sync-action(act) => { root.sync-action(act); }
            refresh-paired-devices => { root.refresh-paired-devices(); }
            remove-paired-device(id) => { root.remove-paired-device(id); }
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
            sync-visible-covers(s, e) => { root.sync-visible-covers(s, e); }
            launch(i,s) => { root.play(i,s); }
            change(i,c) => { root.change(i,c); }
            remove(i,e) => { root.remove(i,e); }
            cloud(i) => { root.cloud(i); }
            pick => { if root.importing { root.cancel-import(); } else if !root.busy { root.pick(); } }
            import-folder => { if !root.busy && !root.importing { root.import-folder(); } }
            import-bios => { if !root.busy && !root.importing { root.import-bios(); } }
            refresh-covers => { if !root.busy && !root.importing { root.refresh-covers(); } }
            open-gfx(i) => { root.open-gfx(i); }
            open-wiiu-mods(i) => { root.open-wiiu-mods(i); }
            open-input-mapper(p) => { root.open-input-mapper(p); }
            step-volume(d) => { root.step-volume(d); }
            toggle-mute => { root.toggle-mute(); }
            cycle-bios-filter(d) => { root.cycle-bios-filter(d); }
            clean-library => { root.clean-library(); }
            remove-all-covers => { root.remove-all-covers(); }
            remove-all-games => { root.remove-all-games(); }
            netplay-text-editing <=> root.netplay-text-editing;
            netplay-subview <=> root.netplay-subview;
            netplay-role: root.netplay-role;
            netplay-active: root.netplay-active;
            netplay-phase: root.netplay-phase;
            netplay-in-single-player: root.netplay-in-single-player;
            netplay-game: root.netplay-game;
            netplay-arcade-label: root.netplay-arcade-label;
            netplay-next-core: root.netplay-next-core;
            netplay-game-supported: root.netplay-game-supported;
            netplay-rom-sha-short: root.netplay-rom-sha-short;
            netplay-recommended: root.netplay-recommended;
            netplay-nearby: root.netplay-nearby;
            netplay-searching: root.netplay-searching;
            netplay-connecting: root.netplay-connecting;
            netplay-required-platform: root.netplay-required-platform;
            netplay-needs-game: root.netplay-needs-game;
            netplay-public <=> root.netplay-public;
            netplay-nickname <=> root.netplay-nickname;
            netplay-interfaces: root.netplay-interfaces;
            netplay-iface-index: root.netplay-iface-index;
            netplay-delay-frames <=> root.netplay-delay-frames;
            netplay-host-endpoint: root.netplay-host-endpoint;
            netplay-host-fingerprint: root.netplay-host-fingerprint;
            netplay-invite-code: root.netplay-invite-code;
            netplay-invite-seconds-left: root.netplay-invite-seconds-left;
            netplay-invite-qr: root.netplay-invite-qr;
            netplay-join-mode <=> root.netplay-join-mode;
            netplay-join-invite-input <=> root.netplay-join-invite-input;
            netplay-join-addr-input <=> root.netplay-join-addr-input;
            netplay-join-fp-input <=> root.netplay-join-fp-input;
            netplay-sas-code: root.netplay-sas-code;
            netplay-compat-checked: root.netplay-compat-checked;
            netplay-compat-ok: root.netplay-compat-ok;
            netplay-compat-diffs: root.netplay-compat-diffs;
            netplay-local-match-label: root.netplay-local-match-label;
            netplay-seats: root.netplay-seats;
            netplay-pending-requests: root.netplay-pending-requests;
            netplay-probe-status: root.netplay-probe-status;
            netplay-probe-summary: root.netplay-probe-summary;
            netplay-probe-warning: root.netplay-probe-warning;
            netplay-test-flash-seat: root.netplay-test-flash-seat;
            netplay-local-ready: root.netplay-local-ready;
            netplay-can-ready: root.netplay-can-ready;
            netplay-can-start: root.netplay-can-start;
            netplay-error-message: root.netplay-error-message;
            open-netplay-join => { root.open-netplay-join(); }
            open-netplay-host(i) => { root.open-netplay-for-detail(i); }
            netplay-refresh-rooms => { root.netplay-refresh-rooms(); }
            netplay-open-create => { root.netplay-open-create(); }
            netplay-scan-qr => { root.netplay-scan-qr(); }
            netplay-quick-join(ep, fp) => { root.netplay-quick-join(ep, fp); }
            netplay-select-recommended(gid) => { root.netplay-select-recommended(gid); }
            netplay-switch-arcade => { root.netplay-switch-arcade(); }
            netplay-cycle-iface(d) => { root.netplay-cycle-iface(d); }
            netplay-step-delay(d) => { root.netplay-step-delay(d); }
            netplay-create-room => { root.netplay-create-room(); }
            netplay-refresh-invite => { root.netplay-refresh-invite(); }
            netplay-revoke-invite => { root.netplay-revoke-invite(); }
            netplay-copy-invite => { root.netplay-copy-invite(); }
            netplay-copy-endpoint => { root.netplay-copy-endpoint(); }
            netplay-paste-clipboard => { root.netplay-paste-clipboard(); }
            netplay-approve-request(c) => { root.netplay-approve-request(c); }
            netplay-reject-request(c) => { root.netplay-reject-request(c); }
            netplay-join-room => { root.netplay-join-room(); }
            netplay-pick-local-rom => { root.netplay-pick-local-rom(); }
            netplay-test-input => { root.netplay-test-input(); }
            netplay-swap-seats => { root.netplay-swap-seats(); }
            netplay-toggle-ready => { root.netplay-toggle-ready(); }
            netplay-run-probe => { root.netplay-run-probe(); }
            netplay-start-match => { root.netplay-start-match(); }
            netplay-leave-room => { root.netplay-leave-room(); }
            netplay-exit-single-player-first => { root.netplay-exit-single-player-first(); }
            focus-shell-keys => { keys.focus(); }
        }
        if root.running: Rectangle {
            background: #02050a;
            Rectangle {
                x: root.view-x;
                y: root.view-y;
                width: root.view-w;
                height: root.view-h;
                background: #03060c;
                if root.frame.width > 0: Image {
                    width: root.frame-display-w > 0 ? min(parent.width, root.frame-display-w * 1px) : parent.width;
                    height: root.frame-display-h > 0 ? min(parent.height, root.frame-display-h * 1px) : parent.height;
                    x: (parent.width - self.width) / 2;
                    y: (parent.height - self.height) / 2;
                    source: root.frame;
                    source-clip-x: root.frame-clip-w > 0 ? root.frame-clip-x : 0;
                    source-clip-y: root.frame-clip-h > 0 ? root.frame-clip-y : 0;
                    source-clip-width: root.frame-clip-w > 0 ? root.frame-clip-w : root.frame.width;
                    source-clip-height: root.frame-clip-h > 0 ? root.frame-clip-h : root.frame.height;
                    image-fit: root.frame-display-w > 0 ? ImageFit.fill : ImageFit.contain;
                    image-rendering: root.running-nearest ? ImageRendering.pixelated : ImageRendering.smooth;
                }
                if (root.frame.width == 0 || root.waiting) && root.menu == 0: Text {
                    text: root.waiting ? UiText.tx(root.is-english, "Waiting for audio focus", "等待音频焦点") : UiText.tx(root.is-english, "Starting…", "正在启动…");
                    color: #fafbff; font-size: 15px;
                    horizontal-alignment: center; vertical-alignment: center;
                }
            }

            // 虚拟手柄全画布悬浮层（正常游玩与单层布局编辑器共享完全一致的 1:1 数据驱动坐标）
            if root.pad-visible && (root.menu == 0 || root.menu == 9) : NesVirtualPad {
                x: 0px; y: 0px; width: parent.width; height: parent.height;
                controls: root.pad-controls;
                pad-theme: root.pad-theme;
                editor-mode: root.menu == 9;
                selected-group: root.pad-editor-group;
                pad-opacity: root.menu == 9 ? 0.94
                    : (root.pad-idle-faded ? 0.45 : (0.50 + 0.25 * root.opacity-index));
            }

            // 游玩期 HUD（横屏极简顶部胶囊与角标；竖屏置于屏下中置工具条）
            if root.menu == 0 : Rectangle {
                background: transparent;
                // 横屏顶部极简性能监控胶囊
                if root.wide && root.perf-enabled : Rectangle {
                    x: (parent.width - self.width) / 2;
                    y: root.inset-top + 2px;
                    width: min(
                        max(140px, parent.width - root.inset-left - root.inset-right - 220px),
                        max(88px, perf-row.preferred-width + 18px)
                    );
                    height: 20px;
                    border-radius: 10px;
                    opacity: (root.pad-idle-faded && !root.perf-thermal-warn) ? 0.36 : 0.88;
                    background: #070E1CC4;
                    border-width: 1px;
                    border-color: #FFFFFF22;
                    clip: true;

                    perf-row := HorizontalLayout {
                        x: 9px; y: 0px; width: parent.width - 18px; height: 20px;
                        spacing: 4px; alignment: center;
                        Rectangle {
                            y: (parent.height - 5px) / 2; width: 5px; height: 5px; border-radius: 2.5px;
                            background: root.perf-tone == 3 ? #FB7185 : root.perf-tone == 2 ? #FBBF24 : root.perf-tone == 1 ? #34D399 : #94A3B8;
                        }
                        Text {
                            text: root.perf-fps;
                            color: root.perf-tone == 3 ? #FB7185 : root.perf-tone == 2 ? #FBBF24 : root.perf-tone == 1 ? #34D399 : #E2E8F0;
                            font-size: 9.5px; font-weight: 800; vertical-alignment: center;
                        }
                        if root.perf-platform != "" : Text {
                            text: "· " + root.perf-platform; color: #93C5FD; font-size: 9px; font-weight: 700; vertical-alignment: center;
                        }
                        if root.perf-res != "" : Text {
                            text: "· " + root.perf-res; color: #E9D5FF; font-size: 9px; font-weight: 600; vertical-alignment: center;
                        }
                        if root.perf-cpu != "" : Text {
                            text: "· " + root.perf-cpu; color: root.perf-thermal-warn ? #FB7185 : #FDE68A; font-size: 9px; font-weight: 700; vertical-alignment: center;
                        }
                        if root.perf-gpu != "" : Text {
                            text: "· " + root.perf-gpu; color: #67E8F9; font-size: 9px; font-weight: 700; vertical-alignment: center;
                        }
                        if root.perf-power != "" : Text {
                            text: "· " + root.perf-power; color: root.perf-power-charging ? #7DD3FC : #4ADE80; font-size: 9px; font-weight: 700; vertical-alignment: center;
                        }
                        if root.fast-forward > 1 : Text {
                            text: "· " + root.fast-forward + "×"; color: #7DD3FC; font-size: 9px; font-weight: 800; vertical-alignment: center;
                        }
                        if root.perf-netplay-rtt-ms >= 0 : Rectangle {
                            y: (parent.height - 14px) / 2;
                            width: artt-txt.preferred-width + 8px; height: 14px; border-radius: 5px;
                            background: root.perf-netplay-rtt-ms >= 90 ? #FB71852E : root.perf-netplay-rtt-ms >= 40 ? #F59E0B2E : #10B9812E;
                            border-width: 1px;
                            border-color: root.perf-netplay-rtt-ms >= 90 ? #FB718566 : root.perf-netplay-rtt-ms >= 40 ? #FBBF2458 : #34D39958;
                            artt-txt := Text {
                                width: parent.width; height: parent.height;
                                text: root.perf-netplay-rtt-ms + " ms";
                                color: root.perf-netplay-rtt-ms >= 90 ? #FDA4AF : root.perf-netplay-rtt-ms >= 40 ? #FDE68A : #34D399;
                                font-size: 8.5px; font-weight: 800;
                                horizontal-alignment: center; vertical-alignment: center;
                            }
                        }
                    }
                }

                // 横屏右上角极简角标组（占角部 <4% 屏幕，远离画面焦点）
                if root.wide && root.touch-screen && root.screen-mode != "" : Rectangle {
                    x: parent.width - root.inset-right - 148px; y: root.inset-top + 2px;
                    width: 68px; height: 34px; border-radius: 17px;
                    opacity: root.pad-idle-faded ? 0.45 : 0.88;
                    background: wsplit-hit.pressed ? #3B82F6 : #0B1424B8;
                    border-width: 1px; border-color: Theme.border-strong;
                    Text {
                        x: 6px; width: parent.width - 12px; height: parent.height;
                        text: root.screen-mode;
                        color: Theme.text-primary; font-size: 11px; font-weight: 750;
                        horizontal-alignment: center; vertical-alignment: center; overflow: elide;
                    }
                    wsplit-hit := TouchArea { clicked => { root.cycle-screen-mode(); } }
                }
                if root.wide : Rectangle {
                    x: parent.width - root.inset-right - 74px; y: root.inset-top + 2px;
                    width: 34px; height: 34px; border-radius: 17px;
                    opacity: root.pad-idle-faded ? 0.45 : 0.88;
                    background: wrot-hit.pressed ? #3B82F6 : #0B1424B8;
                    border-width: 1px; border-color: Theme.border-strong;
                    Icon { width: 16px; height: 16px; name: "rotate"; ink: !root.landscape ? Theme.status-info : Theme.text-primary; }
                    wrot-hit := TouchArea { clicked => { root.toggle-landscape(); } }
                }
                if root.wide : Rectangle {
                    x: parent.width - root.inset-right - 34px; y: root.inset-top + 2px;
                    width: 34px; height: 34px; border-radius: 17px;
                    opacity: root.pad-idle-faded ? 0.45 : 0.88;
                    background: wpause-hit.pressed ? #FF455E : #0B1424B8;
                    border-width: 1px; border-color: Theme.border-strong;
                    Icon { width: 15px; height: 15px; name: "pause"; }
                    wpause-hit := TouchArea { clicked => { root.show-menu(1); } }
                }

                // 竖屏中置功能条（位于屏下 38px 独立带，绝不遮挡画面也绝不与手柄抢空间）
                if !root.wide : Rectangle {
                    x: root.inset-left;
                    y: root.view-y + root.view-h + 4px;
                    width: root.pad-width;
                    height: 36px;
                    border-radius: 18px;
                    background: #08101FE0;
                    border-width: 1px;
                    border-color: #FFFFFF22;

                    if root.perf-enabled : Rectangle {
                        x: 10px; y: 0px;
                        width: max(60px, parent.width - ((root.touch-screen && root.screen-mode != "") ? 168px : 100px));
                        height: 36px; clip: true;
                        HorizontalLayout {
                            width: parent.width; height: 36px; spacing: 5px;
                            Rectangle {
                                y: 15px; width: 6px; height: 6px; border-radius: 3px;
                                background: root.perf-tone == 3 ? #FB7185 : root.perf-tone == 2 ? #FBBF24 : root.perf-tone == 1 ? #34D399 : #94A3B8;
                            }
                            Text {
                                text: root.perf-fps + (root.perf-res != "" ? (" · " + root.perf-res) : "")
                                    + (root.perf-cpu != "" ? (" · " + root.perf-cpu) : "")
                                    + (root.perf-power != "" ? (" · " + root.perf-power) : "")
                                    + (root.perf-netplay-rtt-ms >= 0 ? (" · " + root.perf-netplay-rtt-ms + " ms") : "");
                                color: Theme.text-primary; font-size: 10.5px; font-weight: 700;
                                vertical-alignment: center; overflow: elide;
                            }
                        }
                    }
                    if !root.perf-enabled : Text {
                        x: 12px; y: 0px;
                        width: max(60px, parent.width - ((root.touch-screen && root.screen-mode != "") ? 170px : 102px));
                        height: 36px;
                        text: root.active-title != "" ? root.active-title : "RETROBOX";
                        color: Theme.text-secondary; font-size: 11px; font-weight: 700;
                        vertical-alignment: center; overflow: elide;
                    }
                    if root.touch-screen && root.screen-mode != "" : Rectangle {
                        x: parent.width - 154px; y: 4px; width: 64px; height: 28px; border-radius: 14px;
                        background: psplit-hit.pressed ? #3B82F6 : #14223AE8;
                        border-width: 1px; border-color: Theme.border-subtle;
                        Text {
                            width: parent.width; height: parent.height;
                            text: root.screen-mode; color: Theme.text-primary; font-size: 11px; font-weight: 750;
                            horizontal-alignment: center; vertical-alignment: center; overflow: elide;
                        }
                        psplit-hit := TouchArea { clicked => { root.cycle-screen-mode(); } }
                    }
                    Rectangle {
                        x: parent.width - 84px; y: 4px; width: 32px; height: 28px; border-radius: 14px;
                        background: prot-hit.pressed ? #3B82F6 : #14223AE8;
                        border-width: 1px; border-color: Theme.border-subtle;
                        Icon { width: 15px; height: 15px; name: "rotate"; ink: !root.landscape ? Theme.status-info : Theme.text-primary; }
                        prot-hit := TouchArea { clicked => { root.toggle-landscape(); } }
                    }
                    Rectangle {
                        x: parent.width - 46px; y: 4px; width: 42px; height: 28px; border-radius: 14px;
                        background: ppause-hit.pressed ? #FF455E : #1E293BE8;
                        border-width: 1px; border-color: Theme.border-strong;
                        Icon { width: 14px; height: 14px; name: "pause"; }
                        ppause-hit := TouchArea { clicked => { root.show-menu(1); } }
                    }
                }
            }
            if root.netplay-in-match && root.menu == 0 && !root.netplay-open : NetplayHudOverlay {
                width: parent.width; height: parent.height;
                top-inset: root.top-edge;
                is-english: root.is-english;
                in-match: root.netplay-in-match;
                hud-enabled: root.netplay-hud-enabled;
                pause-open: root.menu != 0;
                is-host: root.netplay-role == "host";
                phase: root.netplay-phase;
                epoch: root.netplay-epoch;
                delay-frames: root.netplay-delay-frames;
                assigned-seat: root.netplay-assigned-seat;
                verified-frame: root.netplay-verified-frame;
                executed-frame: root.netplay-executed-frame;
                wait-count: root.netplay-wait-count;
                max-stall-ms: root.netplay-max-stall-ms;
                audio-underruns: root.netplay-audio-underruns;
                waiting-notice: root.netplay-waiting-notice;
                stall-warning: root.netplay-stall-warning;
                desynced: root.netplay-desynced;
                desync-frame: root.netplay-desync-frame;
                hud-summary: root.netplay-hud-summary;
                has-trace: root.netplay-has-trace;
                resume-delay <=> root.netplay-resume-delay;
                request-resume(d) => { root.netplay-request-resume(d); }
                request-rematch => { root.netplay-request-rematch(); }
                export-trace => { root.netplay-export-trace(); }
                leave-netplay => { root.netplay-leave-room(); }
                open-room => { root.netplay-open-room(); }
            }
            // ── Menu 1..4: PC DetailPauseOverlay / ExitConfirmOverlay / PillButton styling ──
            if root.menu >= 1 && root.menu <= 4 : Rectangle {
                background: Theme.scrim;
                TouchArea {
                    clicked => {
                        if root.menu == 1 { root.show-menu(0); }
                    }
                }
                sheet := Rectangle {
                    property <bool> is-drawer: root.wide && (root.menu == 1 || root.menu == 3);
                    width: root.menu == 2 ? min(440px, root.pad-width) : min(392px, root.pad-width);
                    height: self.is-drawer ? parent.height
                        : root.menu == 1 ? max(260px, min((root.disc-total > 1 || root.active-platform == "psv" || root.active-platform == "wiiu") ? 430px : 386px, root.height - root.top-edge - root.edge))
                        : root.menu == 2 ? max(248px, min(286px, root.height - root.top-edge - root.edge))
                        : root.menu == 3 ? max(320px, min(432px, root.height - root.top-edge - root.edge))
                        : max(236px, min(272px, root.height - root.top-edge - root.edge));
                    x: self.is-drawer ? parent.width - self.width : (parent.width - self.width) / 2;
                    y: self.is-drawer ? 0px : (parent.height - self.height) / 2;
                    border-radius: 18px;
                    border-width: 1px;
                    border-color: root.menu == 2 ? Theme.status-warn : Theme.border-subtle;
                    background: Theme.bg-surface;
                    drop-shadow-blur: 28px; drop-shadow-color: #00000088;
                    TouchArea {}

                    property <length> pad-r: self.is-drawer ? max(18px, root.side) : 18px;
                    property <length> body-y: (self.is-drawer ? root.top-edge : 14px) + 54px;

                    if root.menu != 2 : Text {
                        x: 20px; y: sheet.is-drawer ? root.top-edge : 14px;
                        width: max(1px, parent.width - 20px - sheet.pad-r); height: 18px; overflow: elide;
                        text: root.menu == 1 ? (UiText.tx(root.is-english, "Paused  /  ", "已暂停  /  ") + (root.active-platform == "" ? "RETROBOX" : root.active-platform.to-uppercase()))
                            : root.menu == 3 ? UiText.tx(root.is-english, "Controls  /  Virtual Pad", "控制布局  /  虚拟按键")
                            : UiText.tx(root.is-english, "Save States  /  Slots", "存档管理  /  即时槽位");
                        color: Theme.text-secondary; font-size: 12px; font-weight: 600;
                    }
                    Text {
                        x: 20px;
                        y: root.menu == 2 ? 20px : ((sheet.is-drawer ? root.top-edge : 14px) + 17px);
                        width: max(1px, parent.width - 20px - sheet.pad-r); height: 26px; overflow: elide;
                        text: root.menu == 2 ? (root.can-savestate ? UiText.tx(root.is-english, "Save & Exit Game?", "保存并退出游戏？") : UiText.tx(root.is-english, "Exit Game?", "退出游戏？"))
                            : root.menu == 3 ? UiText.tx(root.is-english, "Virtual Pad Tuning", "虚拟按键调整")
                            : root.menu == 4 ? UiText.tx(root.is-english, "Save / Load State", "即时存档 / 读档")
                            : (root.active-title != "" ? root.active-title : UiText.tx(root.is-english, "Game Paused", "游戏已暂停"));
                        color: Theme.text-primary; font-size: 18px; font-weight: 850;
                    }
                    Text {
                        x: 20px;
                        y: root.menu == 2 ? 50px : ((sheet.is-drawer ? root.top-edge : 14px) + 42px);
                        width: max(1px, parent.width - 20px - sheet.pad-r); height: 18px; overflow: elide;
                        text: root.saving ? UiText.tx(root.is-english, "Processing…", "正在处理…")
                            : root.menu == 2 ? (root.can-savestate ? UiText.tx(root.is-english, "Use Force Exit if the core freezes or fails to save", "异常或卡死无法写入时可点击「强制退出（不保存）」") : UiText.tx(root.is-english, "Native saves from core storage remain preserved", "游戏内原生存档已保存在本地核心目录"))
                            : root.menu == 3 ? UiText.tx(root.is-english, "Changes apply immediately and save on return", "切换即时生效，返回后自动保存")
                            : root.notice == "" ? root.status : root.notice;
                        color: root.notice == "" ? Theme.status-info : Theme.status-ok;
                        font-size: 12px; font-weight: 600;
                    }

                    // Menu 1: PC DetailPauseOverlay-styled action list (Solo vs LAN Match)
                    if root.menu == 1 && !root.netplay-in-match : Flickable {
                        property <bool> has-extra: root.disc-total > 1 || root.active-platform == "psv" || root.active-platform == "wiiu";
                        mouse-drag-pan-enabled: true;
                        x: 20px; y: sheet.body-y + 8px;
                        width: max(1px, parent.width - 20px - sheet.pad-r);
                        height: max(1px, parent.height - self.y - root.edge);
                        content-width: self.width;
                        content-height: has-extra ? 326px : 286px;

                        PillButton {
                            y: 0px; width: parent.width; height: 36px;
                            selected: !root.pad-mode || root.choice == 0;
                            focused: root.pad-mode && root.choice == 0;
                            label: UiText.tx(root.is-english, "Resume", "继续游戏");
                            clicked => { root.show-menu(0); }
                        }
                        PillButton {
                            x: 0px; y: 41px; width: (parent.width - 8px) / 2; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 1;
                            label: root.can-savestate ? UiText.tx(root.is-english, "Save / Load", "存档 / 读档") : UiText.tx(root.is-english, "No Save State", "不支持即时档");
                            clicked => { if root.can-savestate { root.show-menu(4); } }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 41px; width: (parent.width - 8px) / 2; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 2;
                            label: UiText.tx(root.is-english, "Touch Pad", "虚拟按键");
                            clicked => { root.show-menu(3); }
                        }
                        PillButton {
                            x: 0px; y: 81px; width: (parent.width - 8px) / 2; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 3;
                            label: root.active-platform == "wiiu"
                                ? UiText.tx(root.is-english, "Packs & Core", "图形包与核心")
                                : UiText.tx(root.is-english, "Core Options", "核心选项");
                            clicked => { root.open-core-options(); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 81px; width: (parent.width - 8px) / 2; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 4;
                            label: UiText.tx(root.is-english, "Video & Shaders", "画面着色器");
                            clicked => { root.open-gfx(-1); }
                        }
                        Rectangle {
                            y: 121px; width: parent.width; height: 36px; border-radius: Theme.radius-chip;
                            background: Theme.bg-canvas;
                            border-width: (root.pad-mode && root.choice == 5) ? 2px : 1px;
                            border-color: (root.pad-mode && root.choice == 5) ? Theme.focus-ring : Theme.border-subtle;
                            Rectangle {
                                x: 3px; y: 3px; width: 40px; height: 30px; border-radius: 15px;
                                background: vol-dec.pressed ? Theme.bg-surface-hover : Theme.bg-surface;
                                Text { width: parent.width; height: parent.height; text: "−"; color: Theme.text-primary; font-size: 16px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                                vol-dec := TouchArea { clicked => { root.step-volume(-10); } }
                            }
                            Rectangle {
                                x: 46px; y: 2px; width: max(1px, parent.width - 92px); height: 32px; border-radius: 16px;
                                background: mute-ta.pressed ? Theme.bg-surface-hover : transparent;
                                Text {
                                    width: parent.width; height: parent.height;
                                    text: root.audio-muted ? UiText.tx(root.is-english, "Muted (Tap to unmute)", "已静音（点击恢复）")
                                        : (UiText.tx(root.is-english, "Volume ", "音量 ") + root.audio-volume + UiText.tx(root.is-english, "% · Mute", "% · 静音"));
                                    color: root.audio-muted ? Theme.status-warn : Theme.text-primary;
                                    font-size: 12.5px; font-weight: 650; horizontal-alignment: center; vertical-alignment: center;
                                }
                                mute-ta := TouchArea { clicked => { root.toggle-mute(); } }
                            }
                            Rectangle {
                                x: parent.width - 43px; y: 3px; width: 40px; height: 30px; border-radius: 15px;
                                background: vol-inc.pressed ? Theme.bg-surface-hover : Theme.bg-surface;
                                Text { width: parent.width; height: parent.height; text: "+"; color: Theme.text-primary; font-size: 16px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                                vol-inc := TouchArea { clicked => { root.step-volume(10); } }
                            }
                        }
                        PillButton {
                            x: 0px; y: 162px; width: (parent.width - 8px) / 2; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 6;
                            label: UiText.tx(root.is-english, "Speed · ", "倍速 · ") + root.fast-forward + "×";
                            clicked => { root.cycle-speed(); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 162px; width: (parent.width - 8px) / 2; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 7;
                            label: UiText.tx(root.is-english, "Screenshot", "屏幕截图");
                            clicked => { root.take-screenshot(); }
                        }
                        PillButton {
                            x: 0px; y: 202px;
                            width: (parent.width - 8px) / 2;
                            height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 8;
                            label: UiText.tx(root.is-english, "Set Cover", "设为封面");
                            clicked => { root.capture-cover(); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 202px; width: (parent.width - 8px) / 2; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 9;
                            label: UiText.tx(root.is-english, "Restart", "重新开始");
                            clicked => { root.restart-game(); }
                        }
                        if root.disc-total > 1 : PillButton {
                            x: 0px; y: 242px; width: parent.width; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 10;
                            label: UiText.tx(root.is-english, "Disc · ", "切盘 · ") + (root.disc-index + 1) + "/" + root.disc-total;
                            clicked => { root.cycle-disc(); }
                        }
                        if root.disc-total <= 1 && root.active-platform == "psv" : PillButton {
                            x: 0px; y: 242px; width: parent.width; height: 35px; font-size: 13px;
                            selected: root.psv-rear-touch;
                            focused: root.pad-mode && root.choice == 10;
                            label: root.psv-rear-touch
                                ? UiText.tx(root.is-english, "Rear Touch (L2): On", "背部触控 (L2)：已开")
                                : UiText.tx(root.is-english, "Rear Touch (L2): Off", "背部触控 (L2)：已关");
                            clicked => { root.toggle-psv-rear-touch(); }
                        }
                        if root.disc-total <= 1 && root.active-platform == "wiiu" : PillButton {
                            x: 0px; y: 242px; width: parent.width; height: 35px; font-size: 13px;
                            focused: root.pad-mode && root.choice == 10;
                            label: UiText.tx(root.is-english, "Translations & Mods", "汉化包与 Mod");
                            clicked => { root.open-wiiu-mods(-1); }
                        }
                        PillButton {
                            y: parent.has-extra ? 282px : 242px; width: parent.width; height: 38px;
                            focused: root.pad-mode && root.choice == (parent.has-extra ? 11 : 10);
                            accent: true; label: UiText.tx(root.is-english, "Exit Game", "退出游戏");
                            clicked => { root.show-menu(2); }
                        }
                    }

                    // Menu 1 (LAN Netplay): Sync pause, Delay stepper, HUD toggle, Room panel, Rematch, Leave
                    if root.menu == 1 && root.netplay-in-match : Flickable {
                        mouse-drag-pan-enabled: true;
                        x: 20px; y: sheet.body-y + 8px;
                        width: max(1px, parent.width - 20px - sheet.pad-r);
                        height: max(1px, parent.height - self.y - root.edge);
                        content-width: self.width;
                        content-height: 292px;

                        PillButton {
                            y: 0px; width: parent.width; height: 38px;
                            selected: true;
                            label: root.netplay-phase == "paused"
                                ? UiText.tx(root.is-english, "Sync Resume (D=", "同步恢复联机 (D=") + root.netplay-resume-delay + ")"
                                : UiText.tx(root.is-english, "Return To Match", "返回对局");
                            clicked => {
                                if root.netplay-phase == "paused" {
                                    root.netplay-request-resume(root.netplay-resume-delay);
                                }
                                root.show-menu(0);
                            }
                        }
                        Rectangle {
                            y: 44px; width: parent.width; height: 36px; border-radius: Theme.radius-chip;
                            background: Theme.bg-canvas; border-width: 1px; border-color: Theme.border-subtle;
                            Rectangle {
                                x: 3px; y: 3px; width: 40px; height: 30px; border-radius: 15px;
                                background: d-dec.pressed ? Theme.bg-surface-hover : Theme.bg-surface;
                                Text { width: parent.width; height: parent.height; text: "−"; color: Theme.text-primary; font-size: 16px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                                d-dec := TouchArea { clicked => { root.netplay-resume-delay = max(0, root.netplay-resume-delay - 1); } }
                            }
                            Text {
                                x: 46px; width: max(1px, parent.width - 92px); height: parent.height;
                                text: UiText.tx(root.is-english, "Resume Delay D = ", "恢复输入延迟 D = ") + root.netplay-resume-delay;
                                color: Theme.text-primary; font-size: 12.5px; font-weight: 700;
                                horizontal-alignment: center; vertical-alignment: center;
                            }
                            Rectangle {
                                x: parent.width - 43px; y: 3px; width: 40px; height: 30px; border-radius: 15px;
                                background: d-inc.pressed ? Theme.bg-surface-hover : Theme.bg-surface;
                                Text { width: parent.width; height: parent.height; text: "+"; color: Theme.text-primary; font-size: 16px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                                d-inc := TouchArea { clicked => { root.netplay-resume-delay = min(6, root.netplay-resume-delay + 1); } }
                            }
                        }
                        PillButton {
                            x: 0px; y: 86px; width: (parent.width - 8px) / 2; height: 36px; font-size: 13px;
                            label: UiText.tx(root.is-english, "LAN Room", "联机房间面板");
                            clicked => { root.show-menu(0); root.netplay-open-room(); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 86px; width: (parent.width - 8px) / 2; height: 36px; font-size: 13px;
                            label: root.netplay-hud-enabled ? UiText.tx(root.is-english, "Hide HUD", "隐藏 HUD") : UiText.tx(root.is-english, "Show HUD", "显示 HUD");
                            clicked => { root.netplay-toggle-hud(); }
                        }
                        PillButton {
                            x: 0px; y: 128px; width: (parent.width - 8px) / 2; height: 36px; font-size: 13px;
                            label: UiText.tx(root.is-english, "Touch Pad", "虚拟按键");
                            clicked => { root.show-menu(3); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 128px; width: (parent.width - 8px) / 2; height: 36px; font-size: 13px;
                            label: UiText.tx(root.is-english, "Rematch", "再来一局");
                            clicked => { root.netplay-request-rematch(); root.show-menu(0); }
                        }
                        Rectangle {
                            y: 170px; width: parent.width; height: 36px; border-radius: Theme.radius-chip;
                            background: Theme.bg-canvas; border-width: 1px; border-color: Theme.border-subtle;
                            Rectangle {
                                x: 3px; y: 3px; width: 40px; height: 30px; border-radius: 15px;
                                background: npv-dec.pressed ? Theme.bg-surface-hover : Theme.bg-surface;
                                Text { width: parent.width; height: parent.height; text: "−"; color: Theme.text-primary; font-size: 16px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                                npv-dec := TouchArea { clicked => { root.step-volume(-10); } }
                            }
                            Rectangle {
                                x: 46px; y: 2px; width: max(1px, parent.width - 92px); height: 32px; border-radius: 16px;
                                Text {
                                    width: parent.width; height: parent.height;
                                    text: root.audio-muted ? UiText.tx(root.is-english, "Muted (Tap)", "已静音（点击恢复）")
                                        : (UiText.tx(root.is-english, "Volume ", "音量 ") + root.audio-volume + "%");
                                    color: root.audio-muted ? Theme.status-warn : Theme.text-primary;
                                    font-size: 12.5px; font-weight: 650; horizontal-alignment: center; vertical-alignment: center;
                                }
                                TouchArea { clicked => { root.toggle-mute(); } }
                            }
                            Rectangle {
                                x: parent.width - 43px; y: 3px; width: 40px; height: 30px; border-radius: 15px;
                                background: npv-inc.pressed ? Theme.bg-surface-hover : Theme.bg-surface;
                                Text { width: parent.width; height: parent.height; text: "+"; color: Theme.text-primary; font-size: 16px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                                npv-inc := TouchArea { clicked => { root.step-volume(10); } }
                            }
                        }
                        if root.netplay-has-trace : PillButton {
                            y: 212px; width: parent.width; height: 34px; font-size: 12.5px;
                            label: UiText.tx(root.is-english, "Export Desync Trace (.trace)", "导出失步定位日志 (.trace)");
                            clicked => { root.netplay-export-trace(); }
                        }
                        DangerPill {
                            y: root.netplay-has-trace ? 252px : 212px; width: parent.width; height: 38px;
                            label: UiText.tx(root.is-english, "Leave LAN Room", "退出联机房间");
                            clicked => { root.netplay-leave-room(); }
                        }
                    }

                    // Menu 2: PC ExitConfirmOverlay-aligned dialog
                    if root.menu == 2 : Rectangle {
                        x: 20px; y: 84px;
                        width: max(1px, parent.width - 20px - sheet.pad-r); height: max(1px, parent.height - 96px);
                        PillButton {
                            y: 0px; width: parent.width; height: 42px;
                            selected: true; focused: root.pad-mode && root.choice == 1;
                            label: root.can-savestate ? UiText.tx(root.is-english, "Save & Exit", "保存并退出") : UiText.tx(root.is-english, "Exit Game", "退出游戏");
                            clicked => { root.save-action(2, 0); }
                        }
                        DangerPill {
                            y: 50px; width: parent.width; height: 42px;
                            highlighted: root.pad-mode && root.choice == 2;
                            label: UiText.tx(root.is-english, "Force Exit (No Save)", "强制退出（不保存）");
                            clicked => { root.save-action(4, 0); }
                        }
                        PillButton {
                            y: 100px; width: parent.width; height: 40px;
                            focused: root.pad-mode && root.choice == 0;
                            label: UiText.tx(root.is-english, "Cancel", "取消");
                            clicked => { root.show-menu(1); }
                        }
                    }

                    // Menu 3: 全面屏与虚拟手柄快调抽屉（可下钻进入单层 WYSIWYG 布局编辑器 menu == 9）
                    if root.menu == 3 : Flickable {
                        mouse-drag-pan-enabled: true;
                        x: 20px; y: sheet.body-y + 8px;
                        width: max(1px, parent.width - 20px - sheet.pad-r);
                        height: max(1px, parent.height - self.y - root.edge);
                        content-width: self.width;
                        content-height: 318px;

                        PillButton {
                            y: 0px; width: parent.width; height: 36px;
                            accent: true; focused: root.pad-mode && root.choice == 0;
                            label: UiText.tx(root.is-english, "Customize Layout (Drag & Scale Groups)", "自定义分组布局（拖拽 / 缩放 / 隐藏）");
                            clicked => { root.enter-pad-editor(); }
                        }
                        PillButton {
                            y: 41px; width: parent.width; height: 33px; font-size: 12.5px;
                            focused: root.pad-mode && root.choice == 1;
                            label: UiText.tx(root.is-english, "Fill · ", "画面填充 · ")
                                + (root.is-english
                                    ? ["Smart Full (4:3 H)", "Exact Aspect", "Crop <=6%", "Stretch"][root.screen-fill-mode]
                                    : ["智能满屏", "严格等比", "微裁切铺满", "全屏拉伸"][root.screen-fill-mode]);
                            clicked => { root.screen-fill-mode = mod(root.screen-fill-mode + 1, 4); }
                        }
                        PillButton {
                            x: 0px; y: 79px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            focused: root.pad-mode && root.choice == 2;
                            label: UiText.tx(root.is-english, "Skin · ", "皮肤 · ")
                                + (root.is-english
                                    ? ["Glass", "Minimal", "Solid"][root.pad-theme]
                                    : ["高透", "极简轮廓", "实心"][root.pad-theme]);
                            clicked => { root.pad-theme = mod(root.pad-theme + 1, 3); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 79px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            focused: root.pad-mode && root.choice == 3;
                            label: root.claw-shoulders
                                ? UiText.tx(root.is-english, "Shoulders · Claw", "肩键 · 四指爪式")
                                : UiText.tx(root.is-english, "Shoulders · Thumb", "肩键 · 拇指弧位");
                            clicked => { root.claw-shoulders = !root.claw-shoulders; }
                        }
                        PillButton {
                            x: 0px; y: 117px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            label: UiText.tx(root.is-english, "Canvas · ", "横屏 · ")
                                + (root.fullscreen-overlay ? UiText.tx(root.is-english, "Fullscreen", "全屏沉浸") : UiText.tx(root.is-english, "Side Gutters", "两侧留边"));
                            clicked => { root.fullscreen-overlay = !root.fullscreen-overlay; }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 117px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            label: UiText.tx(root.is-english, "Haptic · ", "震动 · ")
                                + (root.is-english ? ["Off", "Light", "Std"][root.haptic-level] : ["关", "轻触", "标准"][root.haptic-level]);
                            clicked => { root.haptic-level = mod(root.haptic-level + 1, 3); }
                        }
                        PillButton {
                            x: 0px; y: 155px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            label: root.floating-stick
                                ? UiText.tx(root.is-english, "Stick · Floating", "摇杆 · 浮动圆心")
                                : UiText.tx(root.is-english, "Stick · Fixed", "摇杆 · 固定圆心");
                            clicked => { root.floating-stick = !root.floating-stick; }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 155px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            label: root.chord-bridge
                                ? UiText.tx(root.is-english, "Chords · On", "连滑桥接 · 开")
                                : UiText.tx(root.is-english, "Chords · Off", "连滑桥接 · 关");
                            clicked => { root.chord-bridge = !root.chord-bridge; }
                        }
                        PillButton {
                            x: 0px; y: 193px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            label: UiText.tx(root.is-english, "Size · ", "大小 · ")
                                + (root.size-index == 0 ? "S" : root.size-index == 1 ? "M" : "L")
                                + " / " + (50 + 25 * root.opacity-index) + "%";
                            clicked => { root.size-index = mod(root.size-index + 1, 3); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 193px; width: (parent.width - 8px) / 2; height: 33px; font-size: 12px;
                            label: root.auto-hide-pad
                                ? UiText.tx(root.is-english, "Pad Hide · Auto", "实体手柄隐触 · 开")
                                : UiText.tx(root.is-english, "Pad Hide · Always", "实体手柄隐触 · 关");
                            clicked => { root.auto-hide-pad = !root.auto-hide-pad; }
                        }
                        PillButton {
                            y: 231px; width: parent.width; height: 33px; font-size: 12px;
                            focused: root.pad-mode && root.choice == 4;
                            label: UiText.tx(root.is-english, "Controllers / Per-Core Remap / Motion", "手柄端口 / 分核心重映射 / 体感");
                            clicked => { root.open-input-mapper(root.active-platform); }
                        }
                        PillButton {
                            y: 270px; width: parent.width; height: 36px;
                            accent: true;
                            label: UiText.tx(root.is-english, "Done", "完成返回");
                            clicked => { root.show-menu(1); }
                        }
                    }

                    // Menu 4: PC Slot Stepper + Save/Load
                    if root.menu == 4 : Rectangle {
                        x: 20px; y: sheet.body-y + 12px;
                        width: max(1px, parent.width - 20px - sheet.pad-r); height: 156px;
                        Rectangle {
                            y: 0px; width: parent.width; height: 42px; border-radius: 21px;
                            background: Theme.bg-canvas;
                            border-width: (root.pad-mode && root.choice == 0) ? 2px : 1px;
                            border-color: (root.pad-mode && root.choice == 0) ? Theme.focus-ring : Theme.border-subtle;
                            Rectangle {
                                x: 4px; y: 4px; width: 46px; height: 34px; border-radius: 17px;
                                background: pslot-dec.has-hover ? Theme.bg-surface-hover : Theme.bg-surface;
                                Icon { name: "chevron-left"; width: 16px; height: 16px; ink: Theme.text-primary; }
                                pslot-dec := TouchArea { clicked => { if !root.saving { root.slot = mod(root.slot + 9, 10); } } }
                            }
                            Text {
                                x: 50px; width: max(1px, parent.width - 100px); height: parent.height;
                                text: UiText.tx(root.is-english, "Manual Slot 0", "手动槽位 0") + root.slot + ((root.slots.length == 10 && root.slots[root.slot]) ? " ●" : " ○");
                                color: (root.slots.length == 10 && root.slots[root.slot]) ? Theme.status-ok : Theme.text-primary;
                                font-size: 14px; font-weight: 700; horizontal-alignment: center; vertical-alignment: center;
                            }
                            TouchArea {
                                x: 50px; width: max(1px, parent.width - 100px); height: parent.height;
                                clicked => { if !root.saving { root.slot = mod(root.slot + 1, 10); } }
                            }
                            Rectangle {
                                x: parent.width - 50px; y: 4px; width: 46px; height: 34px; border-radius: 17px;
                                background: pslot-inc.has-hover ? Theme.bg-surface-hover : Theme.bg-surface;
                                Icon { name: "chevron-right"; width: 16px; height: 16px; ink: Theme.text-primary; }
                                pslot-inc := TouchArea { clicked => { if !root.saving { root.slot = mod(root.slot + 1, 10); } } }
                            }
                        }
                        PillButton {
                            x: 0px; y: 48px; width: (parent.width - 8px) / 2; height: 42px;
                            accent: true; focused: root.pad-mode && root.choice == 1;
                            label: UiText.tx(root.is-english, "Save Slot", "保存到此槽");
                            clicked => { root.save-action(0, root.slot); }
                        }
                        PillButton {
                            x: (parent.width + 8px) / 2; y: 48px; width: (parent.width - 8px) / 2; height: 42px;
                            focused: root.pad-mode && root.choice == 2;
                            label: UiText.tx(root.is-english, "Load Slot", "读取此槽");
                            clicked => { root.save-action(1, root.slot); }
                        }
                        PillButton {
                            y: 98px; width: parent.width; height: 40px;
                            focused: root.pad-mode && root.choice == 3;
                            label: UiText.tx(root.is-english, "Back to Pause", "返回暂停页");
                            clicked => { root.show-menu(1); }
                        }
                    }
                }
            }

            // Menu 5: Shared PC CoreOptionsOverlay (`docs/screenshots/core-options.png`)
            CoreOptionsOverlay {
                width: parent.width; height: parent.height;
                is-english: root.is-english;
                wiiu: root.active-platform == "wiiu";
                open: root.menu == 5;
                options: root.core-options;
                total-count: root.core-opt-total;
                selected-index <=> root.choice;
                query <=> root.core-opt-query;
                category <=> root.core-opt-cat;
                text-edit-active <=> root.core-opt-editing;
                step-option(k, d) => { root.step-core-option(k, d); }
                reset-options() => { root.reset-core-options(); }
                filter-changed() => { root.filter-core-options(root.core-opt-cat, root.core-opt-query); }
                focus-home() => { keys.focus(); }
                close() => { root.show-menu(1); }
            }
        }
        // Menu 9: 单层所见即所得可视化虚拟手柄布局编辑器（无遮罩、点击选中并直接拖拽移动分组）
        if root.running && root.menu == 9 : Rectangle {
            width: parent.width; height: parent.height;
            background: transparent;

            drag-layer := TouchArea {
                property <float> anchor-x: 0;
                property <float> anchor-y: 0;
                property <bool> dragging: false;
                pointer-event(ev) => {
                    if ev.kind == PointerEventKind.down {
                        anchor-x = self.mouse-x / 1px;
                        anchor-y = self.mouse-y / 1px;
                        dragging = true;
                        root.pad-editor-pick-point(anchor-x, anchor-y);
                    } else if ev.kind == PointerEventKind.up || ev.kind == PointerEventKind.cancel {
                        dragging = false;
                    }
                }
                moved => {
                    if self.dragging {
                        let nx = self.mouse-x / 1px;
                        let ny = self.mouse-y / 1px;
                        let dx = nx - self.anchor-x;
                        let dy = ny - self.anchor-y;
                        self.anchor-x = nx;
                        self.anchor-y = ny;
                        if dx != 0 || dy != 0 {
                            root.pad-editor-drag-group(dx, dy);
                        }
                    }
                }
            }

            // 紧凑单层悬浮条（调节上方肩键组时自动避让到底部居中，绝不挡住高亮控件）
            editor-bar := Rectangle {
                property <bool> dodge-top: root.pad-editor-group == 2 || root.pad-editor-group == 3;
                width: min(540px, parent.width - 2 * root.side);
                height: 82px;
                x: (parent.width - self.width) / 2;
                y: self.dodge-top ? (parent.height - root.inset-bottom - 90px) : (root.inset-top + 8px);
                border-radius: 16px;
                background: #08112AE6;
                border-width: 1px;
                border-color: #38BDF888;
                drop-shadow-blur: 18px;
                drop-shadow-color: #00000088;
                TouchArea {}

                // 第一行：< 分组切换 > | 缩放 -/+ | 透明度 -/+ | 显示/隐藏
                HorizontalLayout {
                    x: 8px; y: 6px; width: parent.width - 16px; height: 32px; spacing: 5px;
                    Rectangle {
                        width: 28px; height: 32px; border-radius: 16px;
                        background: gprev.pressed ? #3B82F6 : #142238;
                        Text { text: "◀"; color: white; font-size: 11px; horizontal-alignment: center; vertical-alignment: center; }
                        gprev := TouchArea { clicked => { root.pad-editor-select-group(-1); } }
                    }
                    Rectangle {
                        horizontal-stretch: 1; height: 32px; border-radius: 16px; background: #142238;
                        Text {
                            width: parent.width; height: parent.height;
                            text: root.pad-editor-group-label; color: #7DD3FC; font-size: 11.5px; font-weight: 800;
                            horizontal-alignment: center; vertical-alignment: center; overflow: elide;
                        }
                        TouchArea { clicked => { root.pad-editor-select-group(1); } }
                    }
                    Rectangle {
                        width: 28px; height: 32px; border-radius: 16px;
                        background: gnext.pressed ? #3B82F6 : #142238;
                        Text { text: "▶"; color: white; font-size: 11px; horizontal-alignment: center; vertical-alignment: center; }
                        gnext := TouchArea { clicked => { root.pad-editor-select-group(1); } }
                    }
                    Rectangle {
                        width: 28px; height: 32px; border-radius: 16px; background: sdec.pressed ? #3B82F6 : #142238;
                        Text { text: "−"; color: white; font-size: 14px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                        sdec := TouchArea { clicked => { root.pad-editor-step-scale(-5); } }
                    }
                    Rectangle {
                        width: 52px; height: 32px; border-radius: 16px; background: #0E192B;
                        Text { text: root.pad-editor-scale-pct + "%"; color: white; font-size: 11px; font-weight: 700; horizontal-alignment: center; vertical-alignment: center; }
                    }
                    Rectangle {
                        width: 28px; height: 32px; border-radius: 16px; background: sinc.pressed ? #3B82F6 : #142238;
                        Text { text: "+"; color: white; font-size: 14px; font-weight: 800; horizontal-alignment: center; vertical-alignment: center; }
                        sinc := TouchArea { clicked => { root.pad-editor-step-scale(5); } }
                    }
                    Rectangle {
                        width: 56px; height: 32px; border-radius: 16px;
                        background: root.pad-editor-hidden ? #7F1D1D : #142238;
                        Text {
                            text: root.pad-editor-hidden
                                ? UiText.tx(root.is-english, "Hidden", "已隐藏")
                                : UiText.tx(root.is-english, "Visible", "显示中");
                            color: white; font-size: 11px; font-weight: 750;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                        TouchArea { clicked => { root.pad-editor-toggle-hidden(); } }
                    }
                }

                // 第二行：分组透明度 | 皮肤 | 重置 | 保存继续游玩
                HorizontalLayout {
                    x: 8px; y: 44px; width: parent.width - 16px; height: 32px; spacing: 6px;
                    Rectangle {
                        horizontal-stretch: 1; height: 32px; border-radius: 16px; background: #142238;
                        Text {
                            text: UiText.tx(root.is-english, "Group Op · ", "组透明 · ") + root.pad-editor-opacity-pct + "%";
                            color: white; font-size: 11px; font-weight: 700;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                        TouchArea { clicked => { root.pad-editor-step-opacity(15); } }
                    }
                    Rectangle {
                        width: 82px; height: 32px; border-radius: 16px; background: #142238;
                        Text {
                            text: root.is-english
                                ? ["Glass", "Minimal", "Solid"][root.pad-theme]
                                : ["高透", "极简轮廓", "实心"][root.pad-theme];
                            color: white; font-size: 11px; font-weight: 700;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                        TouchArea { clicked => { root.pad-theme = mod(root.pad-theme + 1, 3); } }
                    }
                    Rectangle {
                        width: 68px; height: 32px; border-radius: 16px; background: rst-ta.pressed ? #991B1B : #273248;
                        Text { text: UiText.tx(root.is-english, "Reset", "重置"); color: white; font-size: 11px; font-weight: 750; horizontal-alignment: center; vertical-alignment: center; }
                        rst-ta := TouchArea { clicked => { root.pad-editor-reset(); } }
                    }
                    Rectangle {
                        width: 96px; height: 32px; border-radius: 16px; background: done-ta.pressed ? #1D4ED8 : #256CEB;
                        Text { text: UiText.tx(root.is-english, "Save & Play", "保存并继续"); color: white; font-size: 11.5px; font-weight: 850; horizontal-alignment: center; vertical-alignment: center; }
                        done-ta := TouchArea { clicked => { root.pad-editor-save(true); } }
                    }
                }
            }
        }
        // Menu 8: Shared PC WiiuModsOverlay (available both from Pause Drawer & Library Detail Drawer)
        if root.menu == 8 : WiiuModsOverlay {
            width: parent.width; height: parent.height;
            top-inset: root.top-edge; bottom-inset: root.edge;
            show-external-pickers: false;
            is-english: root.is-english;
            open: true;
            game-title: root.wiiu-mods-game-title;
            in-session: root.wiiu-mods-in-session;
            loading: root.wiiu-mods-loading;
            mods: root.wiiu-mods;
            session-summary: root.wiiu-mods-session-summary;
            conflict-summary: root.wiiu-mods-conflict-summary;
            jpja-hint: root.wiiu-mods-jpja-hint;
            selected-index <=> root.wiiu-mods-selected;
            toggle-mod(id) => { root.toggle-wiiu-mod(id); }
            move-mod(id, d) => { root.move-wiiu-mod(id, d); }
            rescan() => { root.rescan-wiiu-mods(); }
            close() => { root.close-wiiu-mods(); }
        }
        // Menu 6: Shared PC GfxOverlay (available both from Pause Drawer & Library Detail Drawer)
        if root.menu == 6 : GfxOverlay {
            width: parent.width; height: parent.height;
            is-english: root.is-english;
            key-prompt-style: root.key-prompt-style;
            pad-input: root.pad-mode;
            show-enhance: false;
            top-inset: root.top-edge;
            bottom-inset: root.edge;
            current-platform: root.gfx-platform;
            game-frame: root.gfx-preview;
            canvas-w: root.gfx-canvas-w;
            canvas-h: root.gfx-canvas-h;
            display-w: root.gfx-display-w;
            display-h: root.gfx-display-h;
            gfx-nearest: root.gfx-nearest;
            gfx-info: root.gfx-info;
            gfx-values: root.gfx-values;
            gfx-index <=> root.gfx-index;
            gfx-original <=> root.gfx-original;
            scroll-y <=> root.gfx-scroll-y;
            graphics(op, arg) => { root.graphics(op, arg); }
            adjust-graphics(row, d) => { root.adjust-graphics(row, d); }
        }
        // Menu 7: Controllers P1-P4, Per-Core Remap, Rumble & 6-Axis Motion Overlay
        if root.menu == 7 : MobileInputOverlay {
            width: parent.width; height: parent.height;
            is-english: root.is-english;
            key-prompt-style: root.key-prompt-style;
            scope-label: root.input-scope-label;
            scope-summary: root.input-scope-summary;
            scope-is-ps: root.input-scope-is-ps;
            devices: root.input-devices;
            actions: root.input-actions;
            capturing-action: root.input-cap-action;
            capturing-label: root.input-cap-label;
            deadzone-pct <=> root.deadzone-pct;
            prompt-style <=> root.prompt-style;
            ps-swap <=> root.ps-swap;
            rumble-enabled <=> root.rumble-enabled;
            motion-enabled <=> root.motion-enabled;
            stick-motion <=> root.stick-motion;
            side: root.side; top-edge: root.top-edge; bottom-edge: root.edge;
            close => { root.close-input-mapper(); }
            cycle-scope(d) => { root.cycle-input-scope(d); }
            step-device-port(id, d) => { root.step-device-port(id, d); }
            refresh-devices => { root.refresh-input-devices(); }
            start-capture(act, lbl) => { root.start-input-capture(act, lbl); }
            cancel-capture => { root.cancel-input-capture(); }
            reset-scope => { root.reset-input-scope(); }
            test-rumble(id) => { root.test-rumble(id); }
            recenter-motion => { root.recenter-motion(); }
            persist-prefs => { root.persist(); }
        }
        // LAN Netplay Room Overlay (Host & Guest, Path A Offline Invite & Path B Direct + SAS)
        NetplayRoomOverlay {
            width: parent.width; height: parent.height;
            top-inset: root.top-edge; bottom-inset: root.edge; side-inset: root.side;
            is-english: root.is-english;
            open <=> root.netplay-open;
            text-edit-active <=> root.netplay-text-editing;
            role: root.netplay-role;
            active: root.netplay-active;
            phase: root.netplay-phase;
            in-single-player: root.netplay-in-single-player;
            selected-game: root.netplay-game;
            arcade-label: root.netplay-arcade-label;
            next-core: root.netplay-next-core;
            game-supported: root.netplay-game-supported;
            rom-sha-short: root.netplay-rom-sha-short;
            selected-rom-path-hint: root.netplay-rom-path-hint;
            nickname <=> root.netplay-nickname;
            host-interfaces: root.netplay-interfaces;
            host-iface-index: root.netplay-iface-index;
            delay-frames <=> root.netplay-delay-frames;
            host-endpoint: root.netplay-host-endpoint;
            host-fingerprint: root.netplay-host-fingerprint;
            invite-code: root.netplay-invite-code;
            invite-seconds-left: root.netplay-invite-seconds-left;
            invite-qr: root.netplay-invite-qr;
            join-mode <=> root.netplay-join-mode;
            join-invite-input <=> root.netplay-join-invite-input;
            join-addr-input <=> root.netplay-join-addr-input;
            join-fp-input <=> root.netplay-join-fp-input;
            sas-code: root.netplay-sas-code;
            compat-checked: root.netplay-compat-checked;
            compat-ok: root.netplay-compat-ok;
            compat-diffs: root.netplay-compat-diffs;
            local-match-label: root.netplay-local-match-label;
            seats: root.netplay-seats;
            pending-requests: root.netplay-pending-requests;
            probe-status: root.netplay-probe-status;
            probe-summary: root.netplay-probe-summary;
            probe-warning: root.netplay-probe-warning;
            test-flash-seat: root.netplay-test-flash-seat;
            local-ready: root.netplay-local-ready;
            can-ready: root.netplay-can-ready;
            can-start: root.netplay-can-start;
            error-message: root.netplay-error-message;
            nearby: root.netplay-nearby;
            searching: root.netplay-searching;
            connecting: root.netplay-connecting;
            required-platform: root.netplay-required-platform;
            needs-game: root.netplay-needs-game;
            public-room <=> root.netplay-public;
            switch-arcade => { root.netplay-switch-arcade(); }
            refresh-rooms => { root.netplay-refresh-rooms(); }
            quick-join(ep, fp) => { root.netplay-quick-join(ep, fp); }
            close => { root.netplay-open = false; }
            switch-role(r) => { root.netplay-switch-role(r); }
            cycle-host-iface(d) => { root.netplay-cycle-iface(d); }
            step-delay(d) => { root.netplay-step-delay(d); }
            create-room => { root.netplay-create-room(); }
            refresh-invite => { root.netplay-refresh-invite(); }
            revoke-invite => { root.netplay-revoke-invite(); }
            copy-invite => { root.netplay-copy-invite(); }
            copy-endpoint => { root.netplay-copy-endpoint(); }
            paste-clipboard => { root.netplay-paste-clipboard(); }
            approve-request(c) => { root.netplay-approve-request(c); }
            reject-request(c) => { root.netplay-reject-request(c); }
            join-room => { root.netplay-join-room(); }
            pick-local-rom => { root.netplay-pick-local-rom(); }
            test-input => { root.netplay-test-input(); }
            swap-seats => { root.netplay-swap-seats(); }
            toggle-ready => { root.netplay-toggle-ready(); }
            run-probe => { root.netplay-run-probe(); }
            start-match => { root.netplay-start-match(); }
            leave-room => { root.netplay-leave-room(); }
            exit-single-player-first => { root.netplay-exit-single-player-first(); }
            focus-home => { keys.focus(); }
        }
        LaunchExitOverlay {
            visible: root.menu == 0 && root.dialog-kind == "";
            width: parent.width;
            height: parent.height;
            is-english: root.is-english;
            mode: root.transition-mode;
            title: root.transition-title;
            platform: root.transition-platform;
            art-color: root.transition-art-color;
            cover: root.transition-cover;
            backdrop: root.transition-backdrop;
            core-name: root.transition-core-name;
            phase-label: root.transition-phase;
            detail-label: root.transition-detail;
            step-index: root.transition-step;
            progress-percent: root.transition-progress;
            reduce-motion: root.reduce-motion;
        }
        }
    }
}

#[link(name = "log")]
extern "C" {
    fn __android_log_write(prio: i32, tag: *const u8, text: *const u8) -> i32;
}

extern "C" {
    fn pipe(fds: *mut i32) -> i32;
    fn dup2(oldfd: i32, newfd: i32) -> i32;
    fn read(fd: i32, buf: *mut u8, count: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn signal(sig: i32, handler: usize) -> usize;
}

fn write_android_log(prio: i32, msg: &str) {
    let sanitized = msg.replace('\0', " ");
    let trimmed = sanitized.trim_end_matches(&['\r', '\n'][..]);
    if trimmed.is_empty() {
        return;
    }
    if let Ok(c) = std::ffi::CString::new(trimmed) {
        unsafe {
            __android_log_write(
                prio,
                b"RustStdoutStderr\0".as_ptr(),
                c.as_bytes_with_nul().as_ptr(),
            );
        }
    }
}

/// 用 UTF-8 容错管道接管 stdout/stderr 并屏蔽 SIGPIPE，避免核心打印非 UTF-8 字节导致
/// `android-activity` 日志转发线程断管从而使 `println!`/`eprintln!` 触发 BrokenPipe 崩溃。
fn install_safe_stdio_and_panic_hook() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        unsafe {
            // SIGPIPE (13) -> SIG_IGN (1)
            signal(13, 1);
            let mut fds = [0i32; 2];
            if pipe(fds.as_mut_ptr()) == 0 {
                let _ = dup2(fds[1], 1);
                let _ = dup2(fds[1], 2);
                let _ = close(fds[1]);
                let read_fd = fds[0];
                let _ = std::thread::Builder::new()
                    .name("retro-logcat".into())
                    .spawn(move || {
                        let mut buf = [0u8; 4096];
                        let mut line = Vec::<u8>::with_capacity(512);
                        loop {
                            let n = read(read_fd, buf.as_mut_ptr(), buf.len());
                            if n <= 0 {
                                break;
                            }
                            for &b in &buf[..n as usize] {
                                if b == b'\n' || line.len() >= 3800 {
                                    write_android_log(4, &String::from_utf8_lossy(&line));
                                    line.clear();
                                    if b != b'\n' {
                                        line.push(b);
                                    }
                                } else {
                                    line.push(b);
                                }
                            }
                        }
                        if !line.is_empty() {
                            write_android_log(4, &String::from_utf8_lossy(&line));
                        }
                        let _ = close(read_fd);
                    });
            }
        }
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            write_android_log(6, &format!("RetroBox PANIC: {info}"));
            prev(info);
        }));
    });
}

#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    install_safe_stdio_and_panic_hook();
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
    let ui_font = if std::path::Path::new("/system/fonts/MiSansVF.ttf").is_file() {
        "MiSans VF"
    } else if std::path::Path::new("/system/fonts/NotoSansCJK-Regular.ttc").is_file() {
        "Noto Sans CJK SC"
    } else {
        ""
    };
    window.set_ui_font(ui_font.into());
    let version = option_env!("RETROBOX_ANDROID_VERSION_NAME").unwrap_or(env!("CARGO_PKG_VERSION"));
    window.set_version_label(format!("{version}  ·  ARM64").into());
    let notifier_ui = window.as_weak();
    let _ = window.window().set_rendering_notifier(move |state, api| match state {
        slint::RenderingState::RenderingSetup => {
            if let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api {
                crate::gles_presenter::setup(get_proc_address);
            }
        }
        slint::RenderingState::BeforeRendering => {
            crate::gles_presenter::flush();
        }
        slint::RenderingState::RenderingTeardown => {
            crate::gles_presenter::teardown();
            if let Some(w) = notifier_ui.upgrade() {
                w.set_frame(slint::Image::default());
                w.set_frame_clip_x(0);
                w.set_frame_clip_y(0);
                w.set_frame_clip_w(0);
                w.set_frame_clip_h(0);
            }
        }
        _ => {}
    });
    events::bind(&window, &host);
    let np_pool = netplay::BgPool::start("retro-np-io");
    let netplay_state: netplay::SharedAndroidNetplay = Arc::new(Mutex::new(netplay::NetplayUiState::new()));
    netplay::bind_netplay_actions(&window, &host, &netplay_state, &np_pool);
    window.set_games(std::rc::Rc::new(slint::VecModel::<GameRow>::default()).into());
    window.set_home_indices(std::rc::Rc::new(slint::VecModel::<i32>::default()).into());
    catalog::sync_platform_cards(&window, Default::default());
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
    let filter = Rc::new(RefCell::new((false, String::new(), String::new())));
    let rule = filter.clone();
    let rows = Rc::new(sorted.filter(move |g| {
        let (starred, plat, q) = &*rule.borrow();
        (!*starred || g.favorite)
            && (plat.is_empty() || g.platform.as_str() == plat.as_str())
            && crate::library::matches_search(&g.key, &g.platform, &g.ext, &g.hash, q)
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
    let weak_covers = window.as_weak();
    let host_covers = host.clone();
    window.on_sync_visible_covers(move |start, end| {
        if let Some(w) = weak_covers.upgrade() {
            catalog::sync_visible_covers(&host_covers, &w, start, end);
        }
    });
    let weak_filter = window.as_weak();
    let host_filter = host.clone();
    window.on_filter(move |fav, plat, q, by_recent| {
        let next = (fav, plat.trim().to_owned(), q.trim().to_lowercase());
        let changed = *filter.borrow() != next;
        *filter.borrow_mut() = next;
        if recent.replace(by_recent) != by_recent {
            rows.source_model().reset();
        } else if changed {
            rows.reset();
        }
        if let Some(w) = weak_filter.upgrade() {
            if matches!(w.get_tab(), 1 | 3) {
                catalog::sync_visible_covers(&host_filter, &w, 0, 24);
            }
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
        let Some(w) = weak.upgrade() else { return };
        let prev_kind = w.get_dialog_kind().to_string();
        w.set_dialog_kind("".into());
        if let Some(tx) = control.dialog_reply.lock().unwrap().take() {
            let _ = tx.send(Some(vec![a.into(), b.into(), c.into()]));
            return;
        }
        match (prev_kind.as_str(), a.as_str()) {
            ("import-mode", "file") => catalog::submit(&control, &w, Command::Import),
            ("import-mode", "folder") => catalog::submit(&control, &w, Command::ImportFolder),
            ("bios-mode", "bios-file") => catalog::submit(&control, &w, Command::ImportBios(false)),
            ("bios-mode", "bios-folder") => catalog::submit(&control, &w, Command::ImportBios(true)),
            _ => {}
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
            Command::Rename(
                i as usize,
                g.platform.to_string(),
                g.hash.to_string(),
                g.title.to_string(),
            ),
        );
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_persist(move || {
        if let Some(w) = weak.upgrade() {
            let dz = w.get_deadzone_pct().clamp(10, 50) as u8;
            let ps_swap = w.get_ps_swap();
            let rumble = w.get_rumble_enabled();
            let motion = w.get_motion_enabled();
            let stick_m = w.get_stick_motion();
            let english = w.get_is_english();
            let prev_english = control.is_english.swap(english, Ordering::AcqRel);
            retrobox_emulator::libretro::set_core_language_english(english);
            let fullscreen_overlay = w.get_fullscreen_overlay();
            let avoid_cutout = w.get_avoid_cutout();
            let auto_hide_pad = w.get_auto_hide_pad();
            let screen_fill_mode = w.get_screen_fill_mode().clamp(0, 3) as u8;
            let floating_stick = w.get_floating_stick();
            let claw_shoulders = w.get_claw_shoulders();
            let chord_bridge = w.get_chord_bridge();
            let haptic_level = w.get_haptic_level().clamp(0, 2) as u8;
            let idle_fade = w.get_idle_fade();
            let pad_theme = w.get_pad_theme().clamp(0, 2) as u8;
            let diagonal_bias = w.get_diagonal_bias().clamp(0, 2) as u8;
            control.deadzone_pct.store(dz.into(), Ordering::Release);
            control.controls.lock().unwrap().set_deadzone_pct(dz);
            control.ps_swap.store(ps_swap, Ordering::Release);
            control.rumble_enabled.store(rumble, Ordering::Release);
            control.motion_enabled.store(motion, Ordering::Release);
            control.stick_motion.store(stick_m, Ordering::Release);
            control.fullscreen_overlay.store(fullscreen_overlay, Ordering::Release);
            control.avoid_cutout.store(avoid_cutout, Ordering::Release);
            control.auto_hide_pad.store(auto_hide_pad, Ordering::Release);
            control.screen_fill_mode.store(screen_fill_mode.into(), Ordering::Release);
            control.floating_stick.store(floating_stick, Ordering::Release);
            control.claw_shoulders.store(claw_shoulders, Ordering::Release);
            control.chord_bridge.store(chord_bridge, Ordering::Release);
            control.haptic_level.store(haptic_level.into(), Ordering::Release);
            control.idle_fade.store(idle_fade, Ordering::Release);
            control.pad_theme.store(pad_theme.into(), Ordering::Release);
            control.diagonal_bias.store(diagonal_bias.into(), Ordering::Release);
            let perf_enabled = w.get_perf_enabled();
            control.perf_enabled.store(perf_enabled, Ordering::Release);
            let prefs = crate::library::MobilePrefs {
                size_index: w.get_size_index().max(0) as u8,
                position_index: w.get_position_index().max(0) as u8,
                opacity_index: w.get_opacity_index().max(0) as u8,
                recent: w.get_recent(),
                cover_auto: w.get_cover_auto(),
                volume: w.get_audio_volume().clamp(0, 100) as u8,
                muted: w.get_audio_muted(),
                landscape: w.get_landscape(),
                arcade_core: w.get_arcade_core().max(0) as u8,
                deadzone_pct: dz,
                prompt_style: w.get_prompt_style().clamp(0, 3) as u8,
                ps_swap,
                rumble_enabled: rumble,
                motion_enabled: motion,
                stick_motion: stick_m,
                is_english: english,
                fullscreen_overlay,
                avoid_cutout,
                auto_hide_pad,
                screen_fill_mode,
                floating_stick,
                claw_shoulders,
                chord_bridge,
                haptic_level,
                idle_fade,
                pad_theme,
                diagonal_bias,
                perf_enabled: w.get_perf_enabled(),
                reduce_motion: w.get_reduce_motion(),
            };
            catalog::submit(&control, &w, Command::Preferences(prefs));
            if w.get_running() {
                events::sync_pad_layout(&w, &control);
            }
            if prev_english != english {
                catalog::submit(&control, &w, Command::RefreshBiosLocale(english));
            }
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_toggle_landscape(move || {
        if let Some(w) = weak.upgrade() {
            let next = !w.get_landscape();
            let en = w.get_is_english();
            w.set_landscape(next);
            control.set_landscape(next);
            let msg = if next {
                if en { "Landscape locked" } else { "已锁定横屏" }
            } else if en {
                "Portrait locked"
            } else {
                "已锁定竖屏"
            };
            if w.get_running() {
                w.set_notice(msg.into());
            } else {
                w.set_status(msg.into());
            }
            w.invoke_persist();
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_inspect(move |i| {
        if let Some(w) = weak.upgrade() {
            if let Some(game) = w.get_games().row_data(i as usize) {
                w.set_slots(Default::default());
                catalog::submit(
                    &control,
                    &w,
                    Command::Inspect(game.platform.to_string(), game.hash.to_string()),
                );
            }
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_change(move |i, cover| {
        if let Some(w) = weak.upgrade() {
            if let Some(g) = w.get_games().row_data(i as usize) {
                let platform = g.platform.to_string();
                let hash = g.hash.to_string();
                catalog::submit(
                    &control,
                    &w,
                    if cover {
                        Command::Cover(i as usize, platform, hash)
                    } else {
                        Command::Favorite(i as usize, platform, hash, !g.favorite)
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
                Some((
                    row.platform.to_string(),
                    row.hash.to_string(),
                    row.title.to_string(),
                ))
            };
            catalog::submit(&control, &w, Command::Cloud(target));
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_sync_action(move |action| {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::CloudAction(action.to_string()));
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_refresh_paired_devices(move || {
        if let Some(w) = weak.upgrade() {
            w.set_paired_devices_probing(true);
            cloud::schedule_paired_probe(&control, &weak);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_remove_paired_device(move |device_id| {
        if let Some(w) = weak.upgrade() {
            let id = device_id.trim().to_owned();
            if !id.is_empty() {
                catalog::submit(&control, &w, Command::RemovePairedDevice(id));
            }
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pick(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::Import);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_import_folder(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::ImportFolder);
        }
    });
    let weak = window.as_weak();
    window.on_import_bios(move || {
        if let Some(w) = weak.upgrade() {
            if !w.get_busy() {
                let en = w.get_is_english();
                w.set_dialog_title(
                    (if en { "Import BIOS / Firmware" } else { "导入 BIOS / 固件" }).into(),
                );
                w.set_dialog_detail(
                    (if en {
                        "Pick a firmware file or scan a whole BIOS directory"
                    } else {
                        "选择单个固件或扫描整个 BIOS 目录"
                    })
                    .into(),
                );
                w.set_dialog_kind("bios-mode".into());
            }
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_refresh_covers(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::RefreshCovers);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_cycle_bios_filter(move |delta| {
        if let Some(w) = weak.upgrade() {
            let next = (w.get_bios_filter_mode() + delta).rem_euclid(3);
            w.set_bios_filter_mode(next);
            let rows = control.bios_rows_cache.lock().unwrap().clone();
            w.set_bios_rows(
                std::rc::Rc::new(slint::VecModel::from(catalog::filtered_bios_rows(
                    &rows, next,
                )))
                .into(),
            );
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_clean_library(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::CleanLibrary);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_remove_all_covers(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::RemoveAllCovers);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_remove_all_games(move || {
        if let Some(w) = weak.upgrade() {
            catalog::submit(&control, &w, Command::RemoveAllGames);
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
                        Command::Erase(game.platform.to_string(), game.hash.to_string())
                    } else {
                        Command::Remove(i as usize, game.platform.to_string(), game.hash.to_string())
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
            let layout = crate::pad_spec::template_for_platform(&game.platform).legacy_pad_layout();
            let touch_screen = crate::platforms::domain_profile(&game.platform).is_some_and(|p| p.touch);
            let analog_default = !matches!(layout, 0..=2 | 5);
            control.analog_mode.store(analog_default, Ordering::Release);
            control.flash_collapsed.store(false, Ordering::Release);
            w.set_pad_layout(layout);
            w.set_touch_screen(touch_screen);
            let en = w.get_is_english();
            w.set_psv_rear_touch(false);
            control.psv_rear_touch.store(false, Ordering::Release);
            w.set_can_savestate(!matches!(
                game.platform.as_str(),
                "psv" | "wiiu" | "flash" | "java"
            ));
            w.set_screen_mode(
                session::Host::initial_screen_mode_label(&game.platform, w.get_landscape(), en)
                    .into(),
            );
            w.set_analog_active(analog_default);
            w.set_hardware_pad_present(control.query_hardware_gamepad());
            w.set_pad_idle_faded(false);
            w.set_lx(0);
            w.set_ly(0);
            w.set_rx(0);
            w.set_ry(0);
            w.set_notice("".into());
            let platform = game.platform.to_string();
            let hash = game.hash.to_string();
            let ext = game.ext.to_string();
            let title = game.title.to_string();
            begin_launch_transition(
                &w,
                &game,
                0,
                if en { "Checking ROM & saves…" } else { "正在校验运行环境与存档…" },
            );
            if w.get_sync_state() >= 2 {
                catalog::submit(
                    &control,
                    &w,
                    Command::Prelaunch {
                        index: i as usize,
                        platform,
                        hash,
                        ext,
                        slot,
                        title,
                    },
                );
                return;
            }
            let badge = game.badge.to_string();
            let initial_status = format!("{}  ·  {}", badge, game.core);
            match control.start(
                weak.clone(),
                platform.clone(),
                hash.clone(),
                ext,
                i as usize,
                slot,
            ) {
                Ok(()) => {
                    w.set_active_index(i);
                    w.set_active_platform(platform.into());
                    w.set_active_hash(hash.into());
                    w.set_active_title(title.into());
                    reset_perf_hud(&w, &badge, "");
                    w.set_menu(0);
                    w.set_running(true);
                    events::sync_pad_layout(&w, &control);
                    w.set_status(initial_status.into());
                }
                Err(e) => {
                    clear_transition(&w);
                    w.set_status(e.into());
                }
            }
        }
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_cycle_screen_mode(move || {
        if let Some(w) = weak.upgrade() {
            if w.get_running() && w.get_touch_screen() {
                let plat = w.get_active_platform().to_string();
                w.set_screen_mode(control.cycle_screen_layout(&plat).into());
            }
        }
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_cycle_speed(move || {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() {
            return;
        }
        let next = match w.get_fast_forward() {
            1 => 2,
            2 => 4,
            _ => 1,
        };
        control.set_speed(next as u32);
        w.set_fast_forward(next);
        let en = w.get_is_english();
        let msg = if en {
            format!("Speed set to {next}×")
        } else {
            format!("倍速已切换为 {next}×")
        };
        w.set_notice(msg.into());
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_step_volume(move |delta| {
        let Some(w) = weak.upgrade() else { return };
        let next = (w.get_audio_volume() + delta).clamp(0, 100);
        w.set_audio_volume(next);
        w.set_audio_muted(false);
        control.set_volume(next as u32);
        control.set_muted(false);
        let en = w.get_is_english();
        w.set_notice(
            (if en {
                format!("Volume {next}%")
            } else {
                format!("音量 {next}%")
            })
            .into(),
        );
        w.invoke_persist();
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_toggle_psv_rear_touch(move || {
        let Some(w) = weak.upgrade() else { return };
        let next = !w.get_psv_rear_touch();
        w.set_psv_rear_touch(next);
        control.psv_rear_touch.store(next, Ordering::Release);
        let en = w.get_is_english();
        w.set_notice(
            (if next {
                if en {
                    "PS Vita Rear Touch (L2) enabled"
                } else {
                    "PS Vita 背部触控 (L2) 已开启"
                }
            } else if en {
                "PS Vita Rear Touch (L2) disabled"
            } else {
                "PS Vita 背部触控 (L2) 已关闭"
            })
            .into(),
        );
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_restart_game(move || {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() || w.get_saving() || w.get_netplay_in_match() {
            return;
        }
        w.set_saving(true);
        *control.operation.lock().unwrap() = Some(progress::Command::Restart);
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_toggle_mute(move || {
        let Some(w) = weak.upgrade() else { return };
        let next = !w.get_audio_muted();
        w.set_audio_muted(next);
        control.set_muted(next);
        let en = w.get_is_english();
        let msg = if next {
            if en { "Muted" } else { "已静音" }
        } else if en {
            "Audio restored"
        } else {
            "已恢复音量"
        };
        w.set_notice(msg.into());
        w.invoke_persist();
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_take_screenshot(move || {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() || w.get_saving() {
            return;
        }
        w.set_saving(true);
        crate::gles_presenter::request_snapshot();
        w.window().request_redraw();
        let title = w.get_active_title().to_string();
        let host_bg = control.clone();
        let ui_bg = weak.clone();
        std::thread::Builder::new()
            .name("retro-shot".into())
            .spawn(move || {
                let res = host_bg.capture_screenshot(&title);
                let _ = ui_bg.upgrade_in_event_loop(move |w| {
                    w.set_saving(false);
                    w.set_notice(res.unwrap_or_else(|e| e).into());
                });
            })
            .ok();
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_capture_cover(move || {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() || w.get_saving() {
            return;
        }
        let platform = w.get_active_platform().to_string();
        let hash = w.get_active_hash().to_string();
        if platform.is_empty() || hash.is_empty() {
            return;
        }
        w.set_saving(true);
        crate::gles_presenter::request_snapshot();
        w.window().request_redraw();
        let en = w.get_is_english();
        let host_bg = control.clone();
        let ui_bg = weak.clone();
        std::thread::Builder::new()
            .name("retro-capcover".into())
            .spawn(move || {
                let res = host_bg.capture_cover(&platform, &hash);
                let _ = ui_bg.upgrade_in_event_loop(move |w| {
                    w.set_saving(false);
                    match res {
                        Ok(bytes) => {
                            catalog::update_cover_by_key(&w, &platform, &hash, bytes);
                            w.set_notice(
                                (if en {
                                    "Current frame saved as cover"
                                } else {
                                    "已将当前画面设为游戏封面"
                                })
                                .into(),
                            );
                        }
                        Err(e) => w.set_notice(e.into()),
                    }
                });
            })
            .ok();
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_cycle_disc(move || {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() || w.get_saving() || w.get_disc_total() <= 1 {
            return;
        }
        w.set_saving(true);
        *control.operation.lock().unwrap() = Some(progress::Command::CycleDisc);
    });
    let expanded_pack_groups: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let weak = window.as_weak();
    let control = host.clone();
    let exp_open = Rc::clone(&expanded_pack_groups);
    window.on_open_core_options(move || {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() {
            return;
        }
        exp_open.borrow_mut().clear();
        w.set_core_opt_cat("all".into());
        w.set_core_opt_query("".into());
        refresh_core_options_model(&w, &control, &exp_open.borrow(), "all", "");
        w.set_menu(5);
    });
    let weak = window.as_weak();
    let control = host.clone();
    let exp_flt = Rc::clone(&expanded_pack_groups);
    window.on_filter_core_options(move |cat, query| {
        if let Some(w) = weak.upgrade() {
            refresh_core_options_model(&w, &control, &exp_flt.borrow(), &cat, &query);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    let exp_step = Rc::clone(&expanded_pack_groups);
    window.on_step_core_option(move |key, delta| {
        let Some(w) = weak.upgrade() else { return };
        if key.as_str().starts_with("pack-group/") {
            {
                let mut g = exp_step.borrow_mut();
                if let Some(pos) = g.iter().position(|x| x == key.as_str()) {
                    g.remove(pos);
                } else {
                    g.push(key.to_string());
                }
            }
            let cat = w.get_core_opt_cat().to_string();
            let query = w.get_core_opt_query().to_string();
            refresh_core_options_model(&w, &control, &exp_step.borrow(), &cat, &query);
            return;
        }
        let entries = retrobox_emulator::libretro::core_option_entries();
        let Some(entry) = entries.into_iter().find(|e| e.key == key.as_str()) else {
            return;
        };
        if entry.values.is_empty() {
            return;
        }
        let cur = entry
            .values
            .iter()
            .position(|(v, _)| v == &entry.current_value)
            .unwrap_or(0);
        let len = entry.values.len() as i32;
        let next_idx = ((cur as i32 + delta).rem_euclid(len)) as usize;
        let next_raw = entry.values[next_idx].0.clone();
        if entry.key.starts_with("cemu_zgp_") {
            if let Err(err) = control.update_wiiu_pack_option(&entry.key, &next_raw) {
                w.set_notice(err.into());
                return;
            }
        }
        match retrobox_emulator::libretro::set_core_option(&entry.key, &next_raw) {
            Ok(()) => {
                let en = w.get_is_english();
                let title = entry.display_desc(en);
                let label = entry.display_value_label(&next_raw, en);
                let sep = if en { ": " } else { "：" };
                w.set_notice(format!("{title}{sep}{label}").into());
                let cat = w.get_core_opt_cat().to_string();
                let query = w.get_core_opt_query().to_string();
                refresh_core_options_model(&w, &control, &exp_step.borrow(), &cat, &query);
            }
            Err(e) => w.set_notice(e.into()),
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    let exp_rst = Rc::clone(&expanded_pack_groups);
    window.on_reset_core_options(move || {
        let Some(w) = weak.upgrade() else { return };
        retrobox_emulator::libretro::reset_core_options();
        control.reset_wiiu_pack_options();
        exp_rst.borrow_mut().clear();
        let cat = w.get_core_opt_cat().to_string();
        let query = w.get_core_opt_query().to_string();
        refresh_core_options_model(&w, &control, &exp_rst.borrow(), &cat, &query);
        let en = w.get_is_english();
        w.set_notice(
            (if en {
                "Core options reset to defaults"
            } else {
                "核心选项已恢复默认值"
            })
            .into(),
        );
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_viewport_resized(move |vw, vh| {
        if let Some(w) = weak.upgrade() {
            let scale = w.window().scale_factor().max(1.0);
            control.set_viewport(vw, vh, scale);
        }
    });
    #[derive(Clone, Default)]
    struct WiiuModsUiState {
        rom_path: std::path::PathBuf,
        hash: String,
        return_menu: i32,
        seq: u64,
    }
    let wiiu_mods_state = Arc::new(Mutex::new(WiiuModsUiState::default()));
    let wiiu_mods_io_lock = Arc::new(Mutex::new(()));
    let publish_wiiu_mods = |w: &StartupWindow,
                             scan: &crate::mods::WiiuModScanResult,
                             active_ids: &[String],
                             select_id: Option<&str>| {
        let en = w.get_is_english();
        let (rows, session_summary, conflict_summary, jpja_hint) =
            crate::mods::build_ui_presentation(scan, active_ids, en);
        let sel = select_id
            .and_then(|tid| rows.iter().position(|r| r.id == tid))
            .unwrap_or_else(|| {
                let prev = w.get_wiiu_mods_selected().max(0) as usize;
                prev.min(rows.len().saturating_sub(1))
            });
        let items: Vec<WiiuModItem> = rows
            .into_iter()
            .map(|r| WiiuModItem {
                id: r.id.into(),
                name: r.name.into(),
                format_badge: r.format_badge.into(),
                summary: r.summary.into(),
                path_hint: r.path_hint.into(),
                enabled: r.enabled,
                external: r.external,
                active_now: r.active_now,
                priority_label: r.priority_label.into(),
                conflict_note: r.conflict_note.into(),
            })
            .collect();
        w.set_wiiu_mods(std::rc::Rc::new(slint::VecModel::from(items)).into());
        w.set_wiiu_mods_selected(sel as i32);
        w.set_wiiu_mods_session_summary(session_summary.into());
        w.set_wiiu_mods_conflict_summary(conflict_summary.into());
        w.set_wiiu_mods_jpja_hint(jpja_hint.into());
        w.set_wiiu_mods_loading(false);
    };
    let weak = window.as_weak();
    let control = host.clone();
    let st_open = Arc::clone(&wiiu_mods_state);
    let lock_open = Arc::clone(&wiiu_mods_io_lock);
    let pub_open = publish_wiiu_mods;
    window.on_open_wiiu_mods(move |detail_idx| {
        let Some(w) = weak.upgrade() else { return };
        let (title, platform, hash, in_session, return_menu) = if detail_idx >= 0 {
            let Some(game) = w.get_games().row_data(detail_idx as usize) else {
                return;
            };
            (
                game.title.to_string(),
                game.platform.to_string(),
                game.hash.to_string(),
                false,
                0,
            )
        } else {
            if !w.get_running() {
                return;
            }
            (
                w.get_active_title().to_string(),
                w.get_active_platform().to_string(),
                w.get_active_hash().to_string(),
                true,
                1,
            )
        };
        if platform != "wiiu" || hash.is_empty() {
            return;
        }
        let Ok((rom_path, _guard)) = crate::library::launch_rom_path(&control.root, &platform, &hash)
        else {
            return;
        };
        let seq = {
            let mut st = st_open.lock().unwrap();
            st.rom_path = rom_path.clone();
            st.hash = hash.clone();
            st.return_menu = return_menu;
            st.seq = st.seq.wrapping_add(1);
            st.seq
        };
        w.set_wiiu_mods_game_title(title.into());
        w.set_wiiu_mods_in_session(in_session);
        w.set_wiiu_mods_loading(true);
        w.set_wiiu_mods(std::rc::Rc::new(slint::VecModel::from(Vec::<WiiuModItem>::new())).into());
        w.set_wiiu_mods_session_summary("".into());
        w.set_wiiu_mods_conflict_summary("".into());
        w.set_wiiu_mods_jpja_hint("".into());
        w.set_wiiu_mods_selected(0);
        w.set_menu(8);
        let root = control.root.clone();
        let active_ids = control.active_wiiu_mods.lock().unwrap().clone();
        let ui_bg = weak.clone();
        let st_check = Arc::clone(&st_open);
        let io_lock = Arc::clone(&lock_open);
        let _ = std::thread::Builder::new()
            .name("retro-wiiu-mods".into())
            .spawn(move || {
                let _g = io_lock.lock().unwrap();
                let scan = crate::mods::scan_mods_for_game(&root, &rom_path, &hash);
                let _ = ui_bg.upgrade_in_event_loop(move |w| {
                    if st_check.lock().unwrap().seq == seq {
                        pub_open(&w, &scan, &active_ids, None);
                    }
                });
            });
    });
    let weak = window.as_weak();
    let st_close = Arc::clone(&wiiu_mods_state);
    window.on_close_wiiu_mods(move || {
        if let Some(w) = weak.upgrade() {
            let return_menu = st_close.lock().unwrap().return_menu;
            w.set_menu(return_menu);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    let st_toggle = Arc::clone(&wiiu_mods_state);
    let lock_toggle = Arc::clone(&wiiu_mods_io_lock);
    let pub_toggle = publish_wiiu_mods;
    window.on_toggle_wiiu_mod(move |mod_id| {
        let Some(w) = weak.upgrade() else { return };
        if w.get_wiiu_mods_loading() {
            return;
        }
        let (rom_path, hash, seq) = {
            let mut st = st_toggle.lock().unwrap();
            if st.hash.is_empty() {
                return;
            }
            st.seq = st.seq.wrapping_add(1);
            (st.rom_path.clone(), st.hash.clone(), st.seq)
        };
        w.set_wiiu_mods_loading(true);
        let target = mod_id.to_string();
        let root = control.root.clone();
        let active_ids = control.active_wiiu_mods.lock().unwrap().clone();
        let ui_bg = weak.clone();
        let st_check = Arc::clone(&st_toggle);
        let io_lock = Arc::clone(&lock_toggle);
        let _ = std::thread::Builder::new()
            .name("retro-wiiu-mods".into())
            .spawn(move || {
                let _g = io_lock.lock().unwrap();
                let scan = crate::mods::toggle_mod(&root, &rom_path, &hash, &target);
                let _ = ui_bg.upgrade_in_event_loop(move |w| {
                    if st_check.lock().unwrap().seq == seq {
                        pub_toggle(&w, &scan, &active_ids, Some(&target));
                    }
                });
            });
    });
    let weak = window.as_weak();
    let control = host.clone();
    let st_move = Arc::clone(&wiiu_mods_state);
    let lock_move = Arc::clone(&wiiu_mods_io_lock);
    let pub_move = publish_wiiu_mods;
    window.on_move_wiiu_mod(move |mod_id, delta| {
        let Some(w) = weak.upgrade() else { return };
        if w.get_wiiu_mods_loading() {
            return;
        }
        let (rom_path, hash, seq) = {
            let mut st = st_move.lock().unwrap();
            if st.hash.is_empty() {
                return;
            }
            st.seq = st.seq.wrapping_add(1);
            (st.rom_path.clone(), st.hash.clone(), st.seq)
        };
        w.set_wiiu_mods_loading(true);
        let target = mod_id.to_string();
        let root = control.root.clone();
        let active_ids = control.active_wiiu_mods.lock().unwrap().clone();
        let ui_bg = weak.clone();
        let st_check = Arc::clone(&st_move);
        let io_lock = Arc::clone(&lock_move);
        let _ = std::thread::Builder::new()
            .name("retro-wiiu-mods".into())
            .spawn(move || {
                let _g = io_lock.lock().unwrap();
                let scan = crate::mods::move_mod(&root, &rom_path, &hash, &target, delta);
                let _ = ui_bg.upgrade_in_event_loop(move |w| {
                    if st_check.lock().unwrap().seq == seq {
                        pub_move(&w, &scan, &active_ids, Some(&target));
                    }
                });
            });
    });
    let weak = window.as_weak();
    let control = host.clone();
    let st_rescan = Arc::clone(&wiiu_mods_state);
    let lock_rescan = Arc::clone(&wiiu_mods_io_lock);
    let pub_rescan = publish_wiiu_mods;
    window.on_rescan_wiiu_mods(move || {
        let Some(w) = weak.upgrade() else { return };
        if w.get_wiiu_mods_loading() {
            return;
        }
        let (rom_path, hash, seq) = {
            let mut st = st_rescan.lock().unwrap();
            if st.hash.is_empty() {
                return;
            }
            st.seq = st.seq.wrapping_add(1);
            (st.rom_path.clone(), st.hash.clone(), st.seq)
        };
        w.set_wiiu_mods_loading(true);
        let root = control.root.clone();
        let active_ids = control.active_wiiu_mods.lock().unwrap().clone();
        let ui_bg = weak.clone();
        let st_check = Arc::clone(&st_rescan);
        let io_lock = Arc::clone(&lock_rescan);
        let _ = std::thread::Builder::new()
            .name("retro-wiiu-mods".into())
            .spawn(move || {
                let _g = io_lock.lock().unwrap();
                let scan = crate::mods::scan_mods_for_game(&root, &rom_path, &hash);
                let _ = ui_bg.upgrade_in_event_loop(move |w| {
                    if st_check.lock().unwrap().seq == seq {
                        pub_rescan(&w, &scan, &active_ids, None);
                    }
                });
            });
    });
    struct GfxEditState {
        draft: Profiles,
        scope: String,
        detail_scope: Option<String>,
        platform: String,
        return_menu: i32,
        return_to_library: bool,
        source: Option<Picture>,
    }
    let gfx_state = Rc::new(RefCell::new(GfxEditState {
        draft: Profiles::default(),
        scope: "*".to_owned(),
        detail_scope: None,
        platform: "nes".to_owned(),
        return_menu: 0,
        return_to_library: true,
        source: None,
    }));
    type PreviewJob = (
        Option<Picture>,
        u32,
        u32,
        retrobox_video::graphics::Options,
        bool,
        u64,
    );
    let preview_seq = Rc::new(Cell::new(0u64));
    let preview_latest = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (preview_tx, preview_rx) = mpsc::sync_channel::<PreviewJob>(1);
    {
        let preview_ui = window.as_weak();
        let latest = preview_latest.clone();
        let _ = std::thread::Builder::new()
            .name("retro-gfx-preview".into())
            .spawn(move || {
                for (source, cw, ch, opts, original, seq) in preview_rx {
                    let (rgba, tw, th, dw, dh, nearest) =
                        crate::graphics::render_preview(source.as_ref(), cw, ch, opts, original);
                    if latest.load(Ordering::Acquire) != seq {
                        continue;
                    }
                    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                        rgba.as_slice(),
                        tw,
                        th,
                    );
                    let _ = preview_ui.upgrade_in_event_loop(move |w| {
                        w.set_gfx_preview(slint::Image::from_rgba8(buf));
                        w.set_gfx_canvas_w(cw as f32);
                        w.set_gfx_canvas_h(ch as f32);
                        w.set_gfx_display_w(dw as f32);
                        w.set_gfx_display_h(dh as f32);
                        w.set_gfx_nearest(nearest);
                    });
                }
            });
    }
    let publish_gfx = {
        let preview_tx = preview_tx.clone();
        let preview_seq = preview_seq.clone();
        let preview_latest = preview_latest.clone();
        move |w: &StartupWindow, st: &GfxEditState| {
            let p = crate::graphics::scope_platform(&st.scope, &st.platform);
            let opts = st.draft.effective(&st.scope, p).normalize(p == "nds");
            let en = w.get_is_english();
            let (values, info) =
                crate::graphics::format_values(&st.draft, &st.scope, &st.platform, en);
            w.set_gfx_platform(p.to_ascii_uppercase().into());
            w.set_gfx_info(info.into());
            w.set_gfx_values(
                Rc::new(slint::VecModel::from(
                    values
                        .into_iter()
                        .map(slint::SharedString::from)
                        .collect::<Vec<_>>(),
                ))
                .into(),
            );
            let scale = w.window().scale_factor().max(1.0);
            let sz = w.window().size();
            let log_w = (sz.width as f32 / scale).max(320.0);
            let log_h = (sz.height as f32 / scale).max(240.0);
            let (cw, ch) = if log_w < 560.0 {
                ((log_w - 32.0).round() as u32, (log_h * 0.25).round().clamp(112.0, 220.0) as u32)
            } else {
                ((log_w * 0.46).round().max(160.0) as u32, (log_h - 150.0).round().max(140.0) as u32)
            };
            let seq = preview_seq.get().wrapping_add(1);
            preview_seq.set(seq);
            preview_latest.store(seq, Ordering::Release);
            let _ = preview_tx.try_send((
                st.source.clone(),
                cw.max(120),
                ch.max(120),
                opts,
                w.get_gfx_original(),
                seq,
            ));
        }
    };
    let weak = window.as_weak();
    let control = host.clone();
    let st_open = gfx_state.clone();
    let pub_open = publish_gfx.clone();
    window.on_open_gfx(move |detail_idx| {
        let Some(w) = weak.upgrade() else { return };
        let (platform, detail_scope, source, return_menu, from_lib) = if detail_idx == -2 {
            let sel = w.get_selected_platform().to_string();
            let p = if sel.is_empty() { "nes".to_owned() } else { sel };
            (p, None, None, 0, true)
        } else if detail_idx >= 0 {
            let Some(game) = w.get_games().row_data(detail_idx as usize) else {
                return;
            };
            let p = game.platform.to_string();
            let h = game.hash.to_string();
            let gs = crate::graphics::game_scope(&p, &h);
            (p, Some(gs), None, 0, true)
        } else {
            if !w.get_running() {
                return;
            }
            let p = w.get_active_platform().to_string();
            let h = w.get_active_hash().to_string();
            let gs =
                (!p.is_empty() && !h.is_empty()).then(|| crate::graphics::game_scope(&p, &h));
            let frame = control
                .last_frame
                .lock()
                .unwrap()
                .clone()
                .map(|(fw, fh, data)| (data, fw, fh));
            (p, gs, frame, 1, false)
        };
        let scope = detail_scope
            .clone()
            .unwrap_or_else(|| if detail_idx == -2 || platform.is_empty() { "*".to_owned() } else { platform.clone() });
        let draft = control.display_profiles.lock().unwrap().clone();
        {
            let mut st = st_open.borrow_mut();
            st.draft = draft;
            st.scope = scope;
            st.detail_scope = detail_scope;
            st.platform = platform;
            st.return_menu = return_menu;
            st.return_to_library = from_lib;
            st.source = source;
        }
        w.set_gfx_original(false);
        w.set_gfx_index(0);
        w.set_gfx_scroll_y(0.0);
        pub_open(&w, &st_open.borrow());
        w.set_menu(6);
    });
    let weak = window.as_weak();
    let st_adj = gfx_state.clone();
    let pub_adj = publish_gfx.clone();
    window.on_adjust_graphics(move |row, delta| {
        let Some(w) = weak.upgrade() else { return };
        let mut st = st_adj.borrow_mut();
        let st_ref = &mut *st;
        let _ = crate::graphics::adjust_row(
            &mut st_ref.draft,
            &mut st_ref.scope,
            &st_ref.platform,
            st_ref.detail_scope.as_deref(),
            row,
            delta,
        );
        w.set_gfx_original(false);
        pub_adj(&w, &st);
    });
    let weak = window.as_weak();
    let control = host.clone();
    let st_gfx = gfx_state.clone();
    let pub_gfx = publish_gfx;
    window.on_graphics(move |op, _| {
        let Some(w) = weak.upgrade() else { return };
        let st = st_gfx.borrow();
        match op {
            13 => pub_gfx(&w, &st),
            12 => w.set_menu(st.return_menu),
            11 => {
                let draft = st.draft.clone();
                let target_plat = st.platform.clone();
                let target_scope = st
                    .detail_scope
                    .clone()
                    .unwrap_or_else(|| target_plat.clone());
                let effective = draft
                    .effective(&target_scope, &target_plat)
                    .normalize(target_plat == "nds");
                *control.display_profiles.lock().unwrap() = draft.clone();
                control.display_rev.fetch_add(1, Ordering::Release);
                if !st.return_to_library && !target_plat.is_empty() {
                    crate::graphics::apply_runtime_core_options(&target_plat, effective);
                }
                let root = control.root.clone();
                let ui_save = weak.clone();
                let return_menu = st.return_menu;
                let from_lib = st.return_to_library;
                let en = w.get_is_english();
                w.set_menu(return_menu);
                let _ = std::thread::Builder::new()
                    .name("retro-gfx-save".into())
                    .spawn(move || {
                        let res = crate::graphics::save_profiles(&root, &draft);
                        let _ = ui_save.upgrade_in_event_loop(move |w| {
                            let msg = if res.is_ok() {
                                if en {
                                    "Video & shader settings saved"
                                } else {
                                    "画面与着色器配置已保存"
                                }
                            } else if en {
                                "Failed to save video settings"
                            } else {
                                "画面配置保存失败"
                            };
                            if from_lib {
                                w.set_status(msg.into());
                            } else {
                                w.set_notice(msg.into());
                            }
                        });
                    });
            }
            _ => {}
        }
    });
    let input_scope = Rc::new(RefCell::new("nes".to_owned()));
    let input_return_menu = Rc::new(Cell::new(0i32));
    let input_device_ports = Rc::new(RefCell::new(std::collections::BTreeMap::<i32, i32>::new()));
    let refresh_input_ui = {
        let input_device_ports = input_device_ports.clone();
        move |w: &StartupWindow, host: &Arc<session::Host>, scope: &str| {
            let devs = host.refresh_gamepads();
            let dev_rows: Vec<GamepadDeviceRow> = {
                let ctrls = host.controls.lock().unwrap();
                let overrides = input_device_ports.borrow();
                devs.into_iter()
                    .map(|(id, name)| {
                        let port_index = overrides.get(&id).copied().unwrap_or(0);
                        let assigned_port = ctrls.assigned_port(id) as i32;
                        GamepadDeviceRow {
                            id,
                            name: name.into(),
                            port_index,
                            assigned_port,
                        }
                    })
                    .collect()
            };
            w.set_input_devices(Rc::new(slint::VecModel::from(dev_rows)).into());

            let profile = retrobox_emulator::keymap::core_profile(scope);
            let en = w.get_is_english();
            let plat_label = crate::platforms::find(scope)
                .map_or_else(|| scope.to_ascii_uppercase(), |p| format!("{} · {}", p.badge, p.core_name));
            w.set_input_scope_label(plat_label.into());
            w.set_input_scope_summary(if en { profile.summary_en } else { profile.summary_zh }.into());
            w.set_input_scope_is_ps(matches!(scope, "ps1" | "psp" | "ps2" | "psv"));

            let maps = host.input_maps.lock().unwrap();
            let style = match w.get_prompt_style() {
                1 => "xbox",
                2 => "ps",
                3 => "switch",
                _ => "auto",
            };
            let ps_swap = w.get_ps_swap();
            let custom_map = maps.pads.get(scope);
            let act_rows: Vec<PadActionRow> = profile
                .actions
                .iter()
                .filter(|s| s.bit.is_some())
                .map(|s| {
                    let code = maps.effective_pad_code(scope, s.action, ps_swap);
                    let customized = custom_map.is_some_and(|m| m.contains_key(s.action));
                    let code_label = crate::input::pad_code_label(&code, style, en);
                    PadActionRow {
                        action: s.action.into(),
                        label: if en { s.label_en } else { s.label_zh }.into(),
                        pad_code: code.into(),
                        pad_label: code_label.into(),
                        customized,
                    }
                })
                .collect();
            w.set_input_actions(Rc::new(slint::VecModel::from(act_rows)).into());
        }
    };
    let save_maps_bg = |host: &Arc<session::Host>, maps: crate::input::InputMaps| {
        let root = host.root.clone();
        let _ = std::thread::Builder::new()
            .name("retro-input-save".into())
            .spawn(move || {
                let _ = crate::input::save_input_maps(&root, &maps);
            });
    };
    let weak = window.as_weak();
    let control = host.clone();
    window.on_sync_pad_layout(move || {
        if let Some(w) = weak.upgrade() {
            events::sync_pad_layout(&w, &control);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_enter_pad_editor(move || {
        if let Some(w) = weak.upgrade() {
            let plat = w.get_active_platform().to_string();
            let tpl = crate::pad_spec::template_for_platform(&plat);
            let en = w.get_is_english();
            w.set_notice(
                (if en {
                    format!("Editing: {}", tpl.display_name(true))
                } else {
                    format!("布局编辑：{}", tpl.display_name(false))
                })
                .into(),
            );
            w.set_pad_editor_group(0);
            w.set_menu(9);
            w.invoke_pause_game(true);
            events::sync_pad_layout(&w, &control);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_select_group(move |delta| {
        let Some(w) = weak.upgrade() else { return };
        let next = (w.get_pad_editor_group() + delta).rem_euclid(6);
        w.set_pad_editor_group(next);
        events::sync_pad_editor_readouts(&w, &control);
        events::sync_pad_visuals(&w, &control);
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_pick_point(move |px, py| {
        let Some(w) = weak.upgrade() else { return };
        let picked = {
            let solved = control.solved_layout.lock().unwrap();
            solved.as_ref().and_then(|s| {
                s.controls
                    .iter()
                    .filter(|c| (px - c.cx).abs() <= c.w * 0.75 + 14.0 && (py - c.cy).abs() <= c.h * 0.75 + 14.0)
                    .min_by(|a, b| {
                        let da = (px - a.cx).hypot(py - a.cy);
                        let db = (px - b.cx).hypot(py - b.cy);
                        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|c| i32::from(c.group))
            })
        };
        if let Some(g) = picked {
            w.set_pad_editor_group(g);
            events::sync_pad_editor_readouts(&w, &control);
            events::sync_pad_visuals(&w, &control);
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_drag_group(move |dx, dy| {
        let Some(w) = weak.upgrade() else { return };
        let cw = w.get_pad_canvas_w().max(320.0);
        let ch = w.get_pad_canvas_h().max(320.0);
        let plat = w.get_active_platform().to_string();
        let tpl_key = crate::pad_spec::template_for_platform(&plat).key();
        let landscape = cw > ch;
        let g_idx = w.get_pad_editor_group().clamp(0, 5) as usize;
        {
            let mut store = control.pad_layouts.lock().unwrap();
            let mut layout = store.get(tpl_key, landscape);
            layout.groups[g_idx].dx_norm += dx / cw;
            layout.groups[g_idx].dy_norm += dy / ch;
            store.set(tpl_key, landscape, layout);
        }
        events::sync_pad_layout(&w, &control);
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_step_scale(move |delta_pct| {
        let Some(w) = weak.upgrade() else { return };
        let cw = w.get_pad_canvas_w().max(320.0);
        let ch = w.get_pad_canvas_h().max(320.0);
        let plat = w.get_active_platform().to_string();
        let tpl_key = crate::pad_spec::template_for_platform(&plat).key();
        let landscape = cw > ch;
        let g_idx = w.get_pad_editor_group().clamp(0, 5) as usize;
        {
            let mut store = control.pad_layouts.lock().unwrap();
            let mut layout = store.get(tpl_key, landscape);
            layout.groups[g_idx].scale += (delta_pct as f32) / 100.0;
            store.set(tpl_key, landscape, layout);
        }
        events::sync_pad_layout(&w, &control);
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_step_opacity(move |delta_pct| {
        let Some(w) = weak.upgrade() else { return };
        let cw = w.get_pad_canvas_w().max(320.0);
        let ch = w.get_pad_canvas_h().max(320.0);
        let plat = w.get_active_platform().to_string();
        let tpl_key = crate::pad_spec::template_for_platform(&plat).key();
        let landscape = cw > ch;
        let g_idx = w.get_pad_editor_group().clamp(0, 5) as usize;
        {
            let mut store = control.pad_layouts.lock().unwrap();
            let mut layout = store.get(tpl_key, landscape);
            let next = layout.groups[g_idx].opacity + (delta_pct as f32) / 100.0;
            layout.groups[g_idx].opacity = if next > 1.04 { 0.35 } else { next };
            store.set(tpl_key, landscape, layout);
        }
        events::sync_pad_layout(&w, &control);
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_toggle_hidden(move || {
        let Some(w) = weak.upgrade() else { return };
        let cw = w.get_pad_canvas_w().max(320.0);
        let ch = w.get_pad_canvas_h().max(320.0);
        let plat = w.get_active_platform().to_string();
        let tpl_key = crate::pad_spec::template_for_platform(&plat).key();
        let landscape = cw > ch;
        let g_idx = w.get_pad_editor_group().clamp(0, 5) as usize;
        {
            let mut store = control.pad_layouts.lock().unwrap();
            let mut layout = store.get(tpl_key, landscape);
            layout.groups[g_idx].hidden = !layout.groups[g_idx].hidden;
            store.set(tpl_key, landscape, layout);
        }
        events::sync_pad_layout(&w, &control);
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_reset(move || {
        let Some(w) = weak.upgrade() else { return };
        let cw = w.get_pad_canvas_w().max(320.0);
        let ch = w.get_pad_canvas_h().max(320.0);
        let plat = w.get_active_platform().to_string();
        let tpl_key = crate::pad_spec::template_for_platform(&plat).key();
        let landscape = cw > ch;
        control.pad_layouts.lock().unwrap().reset(tpl_key, landscape);
        control.save_pad_layouts_async();
        events::sync_pad_layout(&w, &control);
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_pad_editor_save(move |resume| {
        let Some(w) = weak.upgrade() else { return };
        control.save_pad_layouts_async();
        w.invoke_persist();
        let next = if resume { 0 } else { 3 };
        w.set_menu(next);
        w.invoke_pause_game(next != 0);
        events::sync_pad_layout(&w, &control);
    });
    let weak = window.as_weak();
    let control = host.clone();
    let sc_open = input_scope.clone();
    let ret_open = input_return_menu.clone();
    let ref_open = refresh_input_ui.clone();
    window.on_open_input_mapper(move |plat| {
        let Some(w) = weak.upgrade() else { return };
        let candidate = plat.trim().to_owned();
        let chosen = if crate::platforms::find(&candidate).is_some() {
            candidate
        } else {
            "nes".to_owned()
        };
        *sc_open.borrow_mut() = chosen.clone();
        ret_open.set(if w.get_running() { 3 } else { 0 });
        w.set_input_capturing(false);
        w.set_input_cap_action("".into());
        w.set_input_cap_label("".into());
        ref_open(&w, &control, &chosen);
        w.set_menu(7);
    });
    let weak = window.as_weak();
    let ret_close = input_return_menu.clone();
    window.on_close_input_mapper(move || {
        let Some(w) = weak.upgrade() else { return };
        w.set_input_capturing(false);
        w.set_input_cap_action("".into());
        w.set_input_cap_label("".into());
        w.set_menu(ret_close.get());
        w.invoke_persist();
    });
    let weak = window.as_weak();
    let control = host.clone();
    let sc_cyc = input_scope.clone();
    let ref_cyc = refresh_input_ui.clone();
    window.on_cycle_input_scope(move |delta| {
        let Some(w) = weak.upgrade() else { return };
        let all = crate::platforms::all();
        let cur_s = sc_cyc.borrow().clone();
        let idx = all.iter().position(|p| p.id == cur_s).unwrap_or(0);
        let next = all[(idx as i32 + delta).rem_euclid(all.len() as i32) as usize].id;
        *sc_cyc.borrow_mut() = next.to_owned();
        w.set_input_capturing(false);
        w.set_input_cap_action("".into());
        ref_cyc(&w, &control, next);
    });
    let weak = window.as_weak();
    let control = host.clone();
    let sc_dev = input_scope.clone();
    let map_ports = input_device_ports.clone();
    let ref_dev = refresh_input_ui.clone();
    window.on_step_device_port(move |dev_id, delta| {
        let Some(w) = weak.upgrade() else { return };
        let cur = map_ports.borrow().get(&dev_id).copied().unwrap_or(0);
        let next = (cur + delta).rem_euclid(5);
        if next == 0 {
            map_ports.borrow_mut().remove(&dev_id);
        } else {
            map_ports.borrow_mut().insert(dev_id, next);
        }
        control
            .controls
            .lock()
            .unwrap()
            .set_device_port(dev_id, if next == 0 { None } else { Some((next - 1) as usize) });
        ref_dev(&w, &control, &sc_dev.borrow());
    });
    let weak = window.as_weak();
    let control = host.clone();
    let sc_ref = input_scope.clone();
    let ref_btn = refresh_input_ui.clone();
    window.on_refresh_input_devices(move || {
        if let Some(w) = weak.upgrade() {
            ref_btn(&w, &control, &sc_ref.borrow());
        }
    });
    let weak = window.as_weak();
    window.on_start_input_capture(move |act, lbl| {
        if let Some(w) = weak.upgrade() {
            w.set_input_cap_action(act);
            w.set_input_cap_label(lbl);
            w.set_input_capturing(true);
        }
    });
    let weak = window.as_weak();
    window.on_cancel_input_capture(move || {
        if let Some(w) = weak.upgrade() {
            w.set_input_capturing(false);
            w.set_input_cap_action("".into());
            w.set_input_cap_label("".into());
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    let sc_cap = input_scope.clone();
    let ref_cap = refresh_input_ui.clone();
    window.on_capture_pad_input(move |_dev_id, raw_bit| {
        let Some(w) = weak.upgrade() else { return };
        let action = w.get_input_cap_action().to_string();
        w.set_input_capturing(false);
        w.set_input_cap_action("".into());
        w.set_input_cap_label("".into());
        if action.is_empty() {
            return;
        }
        let Some(code) = crate::input::android_raw_bit_to_code(raw_bit.max(0) as u32) else {
            return;
        };
        let scope = sc_cap.borrow().clone();
        let en = w.get_is_english();
        let snapshot = {
            let mut maps = control.input_maps.lock().unwrap();
            let swapped = maps.assign_and_swap(&scope, &action, code);
            let msg = if let Some((other, _)) = swapped {
                if en {
                    format!("Bound {action} -> {code} (swapped with {other})")
                } else {
                    format!("已绑定 {action} -> {code}（并与 {other} 自动互换）")
                }
            } else if en {
                format!("Bound {action} -> {code}")
            } else {
                format!("已绑定 {action} -> {code}")
            };
            if w.get_running() {
                w.set_notice(msg.into());
            } else {
                w.set_status(msg.into());
            }
            maps.clone()
        };
        save_maps_bg(&control, snapshot);
        ref_cap(&w, &control, &scope);
    });
    let weak = window.as_weak();
    let control = host.clone();
    let sc_rst = input_scope.clone();
    let ref_rst = refresh_input_ui;
    window.on_reset_input_scope(move || {
        let Some(w) = weak.upgrade() else { return };
        let scope = sc_rst.borrow().clone();
        let snapshot = {
            let mut maps = control.input_maps.lock().unwrap();
            maps.reset_platform(&scope);
            maps.clone()
        };
        save_maps_bg(&control, snapshot);
        ref_rst(&w, &control, &scope);
        let msg = if w.get_is_english() {
            "Core mapping reset to defaults"
        } else {
            "当前核心映射已恢复默认"
        };
        if w.get_running() {
            w.set_notice(msg.into());
        } else {
            w.set_status(msg.into());
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_test_rumble(move |dev_id| {
        control.trigger_rumble(dev_id, 46_000, 28_000);
        if let Some(w) = weak.upgrade() {
            let msg = if w.get_is_english() {
                "Rumble test triggered"
            } else {
                "已触发震动测试"
            };
            if w.get_running() {
                w.set_notice(msg.into());
            } else {
                w.set_status(msg.into());
            }
        }
    });
    let weak = window.as_weak();
    let control = host.clone();
    window.on_recenter_motion(move || {
        control.recenter_motion();
        if let Some(w) = weak.upgrade() {
            let msg = if w.get_is_english() {
                "6-axis motion zero calibrated"
            } else {
                "6 轴体感零点已校准"
            };
            if w.get_running() {
                w.set_notice(msg.into());
            } else {
                w.set_status(msg.into());
            }
        }
    });
    let control = host.clone();
    let weak = window.as_weak();
    window.on_save_action(move |op, slot| {
        let Some(w) = weak.upgrade() else { return };
        if !w.get_running() {
            return;
        }
        let en = w.get_is_english();
        if matches!(op, 2 | 4) && !control.session_alive.load(Ordering::Acquire) {
            w.invoke_raw(8, 0, 0., 0.);
            w.set_saving(false);
            w.set_waiting(false);
            w.set_running(false);
            w.set_menu(0);
            clear_transition(&w);
            w.set_fast_forward(1);
            w.set_disc_index(0);
            w.set_disc_total(0);
            clear_game_frame(&w);
            reset_perf_hud(&w, "", "");
            w.set_status((if en { "Game session ended" } else { "游戏会话已结束" }).into());
            return;
        }
        if op == 4 {
            w.set_saving(true);
            w.set_menu(0);
            begin_exit_transition(
                &w,
                0,
                25,
                if en { "Force exiting…" } else { "正在强制停止核心并退出…" },
                "",
            );
            w.set_notice((if en { "Force exiting…" } else { "正在强制退出…" }).into());
            *control.operation.lock().unwrap() = Some(progress::Command::ForceExit);
            control.stop.store(true, Ordering::Release);
            let guard_host = control.clone();
            let guard_ui = weak.clone();
            let _ = std::thread::Builder::new()
                .name("retro-exit-guard".into())
                .spawn(move || {
                    for _ in 0..28 {
                        if !guard_host.session_alive.load(Ordering::Acquire) {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    if guard_host.session_alive.load(Ordering::Acquire) {
                        session::Host::mark_poisoned();
                        let _ = guard_ui.upgrade_in_event_loop(move |w| {
                            if w.get_running() && w.get_saving() {
                                w.invoke_raw(8, 0, 0., 0.);
                                w.set_saving(false);
                                w.set_waiting(false);
                                w.set_running(false);
                                w.set_menu(0);
                                clear_transition(&w);
                                w.set_fast_forward(1);
                                w.set_disc_index(0);
                                w.set_disc_total(0);
                                clear_game_frame(&w);
                                w.set_status(
                                    (if en {
                                        "Core shutdown timed out; forced detach (restart app recommended)"
                                    } else {
                                        "核心关闭超时，已强制脱离（建议重启应用）"
                                    })
                                    .into(),
                                );
                            }
                        });
                    }
                });
            return;
        }
        if w.get_saving() {
            return;
        }
        let command = match op {
            0 if (0..=9).contains(&slot) => progress::Command::Save(slot as u32),
            1 if (0..=9).contains(&slot) => progress::Command::Load(slot as u32),
            2 => {
                w.set_menu(0);
                begin_exit_transition(
                    &w,
                    0,
                    20,
                    if en { "Saving progress cleanly…" } else { "正在捕获并保存游戏进度…" },
                    "",
                );
                progress::Command::Exit
            }
            3 => progress::Command::CycleDisc,
            _ => return,
        };
        w.set_saving(true);
        *control.operation.lock().unwrap() = Some(command);
    });
    window.run().expect("run RetroBox event loop");
    netplay_state.lock().unwrap().coordinator.shutdown("android activity exiting");
    host.destroyed.store(true, Ordering::Release);
    host.stop.store(true, Ordering::Release);
    host.dialog_reply.lock().unwrap().take();
}

fn core_option_category(key: &str) -> &'static str {
    if key.starts_with("cemu_zgp_") {
        return "packs";
    }
    let k = key.to_ascii_lowercase();
    if ["audio", "sound", "volume", "mic", "dsp", "aac", "mute", "reverb"]
        .iter()
        .any(|kw| k.contains(kw))
    {
        return "audio";
    }
    if [
        "input",
        "pad",
        "stick",
        "deadzone",
        "rumble",
        "touch",
        "gyro",
        "motion",
        "mouse",
        "pointer",
        "stylus",
        "controller",
        "lightgun",
        "dpad",
        "trigger",
        "button",
        "multitap",
    ]
    .iter()
    .any(|kw| k.contains(kw))
    {
        return "input";
    }
    if [
        "video",
        "gfx",
        "gpu",
        "render",
        "resolution",
        "res",
        "shader",
        "vulkan",
        "metal",
        "opengl",
        "vsync",
        "aspect",
        "filter",
        "msaa",
        "anisotrop",
        "fps",
        "frame",
        "widescreen",
        "screen",
        "layout",
        "scale",
        "texture",
        "color",
        "palette",
        "scanline",
    ]
    .iter()
    .any(|kw| k.contains(kw))
    {
        return "video";
    }
    "system"
}

fn refresh_core_options_model(
    w: &StartupWindow,
    host: &session::Host,
    expanded: &[String],
    cat: &str,
    query: &str,
) {
    let q = query.trim().to_ascii_lowercase();
    let en = w.get_is_english();
    let entries = retrobox_emulator::libretro::core_option_entries();
    let total = entries.iter().filter(|e| !e.values.is_empty()).count() as i32;
    let rows: Vec<CoreOptionItem> = if cat == "packs" {
        let paths = host.pack_paths.lock().unwrap();
        retrobox_emulator::wiiu_packs::build_pack_tree_rows(entries, &paths, expanded, &q, en)
            .into_iter()
            .map(|r| CoreOptionItem {
                key: r.key.into(),
                desc: r.desc.into(),
                info: r.info.into(),
                current_value: r.current_value.into(),
                current_label: r.current_label.into(),
                choices_text: String::new().into(),
            })
            .collect()
    } else {
        let wanted_cat = matches!(cat, "video" | "audio" | "input" | "system").then_some(cat);
        entries
            .into_iter()
            .filter(|e| !e.values.is_empty())
            .filter_map(|e| {
                let category = core_option_category(&e.key);
                if let Some(wc) = wanted_cat {
                    if category != wc {
                        return None;
                    }
                }
                let desc = e.display_desc(en);
                let info = e.display_info(en);
                let current_label = e.display_value_label(&e.current_value, en);
                if !q.is_empty()
                    && !desc.to_ascii_lowercase().contains(&q)
                    && !info.to_ascii_lowercase().contains(&q)
                    && !e.key.to_ascii_lowercase().contains(&q)
                    && !current_label.to_ascii_lowercase().contains(&q)
                {
                    return None;
                }
                Some(CoreOptionItem {
                    key: e.key.into(),
                    desc: desc.into(),
                    info: info.into(),
                    current_value: e.current_value.into(),
                    current_label: current_label.into(),
                    choices_text: String::new().into(),
                })
            })
            .collect()
    };
    w.set_core_opt_total(total);
    w.set_core_options(std::rc::Rc::new(slint::VecModel::from(rows)).into());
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

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_QrScannerActivity_nativeDecodeQrLuma(
    env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
    y_plane: jni::objects::JByteArray<'_>,
    width: jni::sys::jint,
    height: jni::sys::jint,
    row_stride: jni::sys::jint,
) -> jni::sys::jstring {
    let Ok(raw) = env.convert_byte_array(&y_plane) else {
        return std::ptr::null_mut();
    };
    let (Ok(w), Ok(h), Ok(stride)) = (
        usize::try_from(width),
        usize::try_from(height),
        usize::try_from(row_stride),
    ) else {
        return std::ptr::null_mut();
    };
    let Some(decoded) = retrobox_netplay::qr_decode::decode_qr_luma_strided(&raw, w, h, stride)
    else {
        return std::ptr::null_mut();
    };
    env.new_string(decoded)
        .map(jni::objects::JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_QrScannerActivity_nativeDecodeQrRgba(
    env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
    rgba: jni::objects::JByteArray<'_>,
    width: jni::sys::jint,
    height: jni::sys::jint,
) -> jni::sys::jstring {
    let Ok(raw) = env.convert_byte_array(&rgba) else {
        return std::ptr::null_mut();
    };
    let (Ok(w), Ok(h)) = (usize::try_from(width), usize::try_from(height)) else {
        return std::ptr::null_mut();
    };
    let Some(decoded) = retrobox_netplay::qr_decode::decode_qr_rgba(&raw, w, h) else {
        return std::ptr::null_mut();
    };
    env.new_string(decoded)
        .map(jni::objects::JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

pub(crate) fn reset_perf_hud(w: &StartupWindow, platform_badge: &str, res: &str) {
    w.set_perf_tone(0);
    w.set_perf_fps("-- FPS".into());
    w.set_perf_platform(platform_badge.into());
    w.set_perf_res(res.into());
    w.set_perf_cpu("".into());
    w.set_perf_gpu("".into());
    w.set_perf_power("".into());
    w.set_perf_thermal_warn(false);
    w.set_perf_power_charging(false);
}

pub(crate) fn apply_perf_hud(
    w: &StartupWindow,
    tone: i32,
    fps_text: &str,
    res_text: &str,
    tel: &crate::telemetry::PerfTelemetryText,
) {
    w.set_perf_tone(tone);
    w.set_perf_fps(fps_text.into());
    w.set_perf_res(res_text.into());
    w.set_perf_cpu(tel.cpu.clone().into());
    w.set_perf_gpu(tel.gpu.clone().into());
    w.set_perf_power(tel.power.clone().into());
    w.set_perf_thermal_warn(tel.thermal_warn);
    w.set_perf_power_charging(tel.power_charging);
}

pub(crate) fn begin_launch_transition(w: &StartupWindow, game: &GameRow, step: i32, phase: &str) {
    w.set_transition_title(game.title.clone());
    w.set_transition_platform(game.badge.clone());
    w.set_transition_core_name(game.core.clone());
    w.set_transition_art_color(game.art_color);
    w.set_transition_cover(game.cover.clone());
    w.set_transition_backdrop(game.cover.clone());
    w.set_transition_step(step);
    w.set_transition_progress(-1);
    w.set_transition_phase(phase.into());
    w.set_transition_detail("".into());
    w.set_transition_mode("launching".into());
}

pub(crate) fn begin_exit_transition(
    w: &StartupWindow,
    step: i32,
    progress: i32,
    phase: &str,
    detail: &str,
) {
    if w.get_transition_mode().as_str() != "exiting" {
        let idx = w.get_active_index();
        if idx >= 0 {
            if let Some(g) = w.get_games().row_data(idx as usize) {
                w.set_transition_title(g.title.clone());
                w.set_transition_platform(g.badge.clone());
                w.set_transition_core_name(g.core.clone());
                w.set_transition_art_color(g.art_color);
                w.set_transition_cover(g.cover.clone());
                w.set_transition_backdrop(g.cover);
            }
        }
        if w.get_transition_title().is_empty() {
            w.set_transition_title(w.get_active_title());
        }
    }
    w.set_transition_step(step);
    w.set_transition_progress(progress);
    w.set_transition_phase(phase.into());
    w.set_transition_detail(detail.into());
    w.set_transition_mode("exiting".into());
}

pub(crate) fn finish_exit_transition_smooth(w: &StartupWindow) {
    if w.get_transition_mode().is_empty() {
        return;
    }
    let en = w.get_is_english();
    w.set_transition_step(3);
    w.set_transition_progress(100);
    w.set_transition_phase(
        if en {
            "Progress saved safely"
        } else {
            "已安全保存并返回"
        }
        .into(),
    );
    w.set_transition_detail("".into());
    if w.get_reduce_motion() {
        clear_transition(w);
        return;
    }
    let weak = w.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
        if let Some(w) = weak.upgrade() {
            if w.get_transition_mode() == "exiting" && !w.get_running() {
                clear_transition(&w);
            }
        }
    });
}

pub(crate) fn clear_transition(w: &StartupWindow) {
    w.set_transition_mode("".into());
    w.set_transition_progress(-1);
    w.set_transition_detail("".into());
}

pub(crate) fn clear_game_frame(w: &StartupWindow) {
    w.set_frame(slint::Image::default());
    w.set_frame_clip_x(0);
    w.set_frame_clip_y(0);
    w.set_frame_clip_w(0);
    w.set_frame_clip_h(0);
    w.set_frame_display_w(0.0);
    w.set_frame_display_h(0.0);
    w.set_running_nearest(true);
}

pub(crate) fn apply_game_frame_cpu(
    w: &StartupWindow,
    pixels: slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    clip: [i32; 4],
    dw_log: f32,
    dh_log: f32,
    nearest: bool,
) {
    w.set_frame(slint::Image::from_rgba8(pixels));
    w.set_frame_clip_x(clip[0]);
    w.set_frame_clip_y(clip[1]);
    w.set_frame_clip_w(clip[2]);
    w.set_frame_clip_h(clip[3]);
    w.set_running_nearest(nearest);
    w.set_frame_display_w(dw_log);
    w.set_frame_display_h(dh_log);
}

pub(crate) fn apply_game_frame_gpu_or_fallback(
    w: &StartupWindow,
    rgba: &Arc<Vec<u8>>,
    src_dims: [u32; 2],
    disp_dims: [u32; 2],
    opts: retrobox_video::graphics::Options,
    speed: u32,
    extra_cut_y: u32,
    step_us: u64,
    dw_log: f32,
    dh_log: f32,
) {
    let [sw, sh] = src_dims;
    if let Some((img, clip)) = crate::gles_presenter::stage_rgba(
        rgba,
        src_dims,
        disp_dims,
        opts,
        speed,
        extra_cut_y,
        step_us,
    ) {
        w.set_frame(img);
        w.set_frame_clip_x(clip[0]);
        w.set_frame_clip_y(clip[1]);
        w.set_frame_clip_w(clip[2]);
        w.set_frame_clip_h(clip[3]);
        w.set_running_nearest(!opts.linear);
        w.set_frame_display_w(dw_log);
        w.set_frame_display_h(dh_log);
    } else {
        let pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            rgba.as_slice(),
            sw,
            sh,
        );
        let clip = crate::graphics::crop_clip_rect(sw, sh, opts.crop, extra_cut_y);
        apply_game_frame_cpu(w, pixels, clip, dw_log, dh_log, !opts.linear);
    }
}

pub(crate) fn apply_game_frame_ahb_or_skip(
    w: &StartupWindow,
    ahb_ptr: usize,
    lease: Arc<retrobox_video::enhance::NativeSurfaceLease>,
    src_dims: [u32; 2],
    disp_dims: [u32; 2],
    opts: retrobox_video::graphics::Options,
    speed: u32,
    extra_cut_y: u32,
    step_us: u64,
    dw_log: f32,
    dh_log: f32,
) -> bool {
    let Some(img) = crate::gles_presenter::stage_ahb(
        ahb_ptr,
        lease,
        src_dims,
        disp_dims,
        opts,
        speed,
        extra_cut_y,
        step_us,
    ) else {
        return false;
    };
    w.set_frame(img);
    w.set_frame_clip_x(0);
    w.set_frame_clip_y(0);
    w.set_frame_clip_w(0);
    w.set_frame_clip_h(0);
    w.set_running_nearest(!opts.linear);
    w.set_frame_display_w(dw_log);
    w.set_frame_display_h(dh_log);
    true
}
