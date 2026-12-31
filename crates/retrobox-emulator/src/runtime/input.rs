//! 键鼠、四端口手柄、体感与震动。
use super::*;
use crate::libretro::{SensorState, NEUTRAL_SENSOR_STATE};
use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Replay, Repeat, Ticks};
use gilrs::{Button, EventType, GamepadId, Gilrs};
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, Default)]
struct PadSlotState {
    id: Option<GamepadId>,
    raw_buttons: u16,
    pending_buttons: u16,
    lx: f32,
    ly: f32,
    rx: f32,
    ry: f32,
}

impl PadSlotState {
    fn press(&mut self, button: Button, gameplay: bool, p1: bool) -> bool {
        let mask = raw_gamepad_mask(button);
        self.raw_buttons |= mask;
        if gameplay {
            self.pending_buttons |= mask;
            if p1 && pause_chord(self.raw_buttons, button) {
                let chord = raw_gamepad_mask(Button::Select) | raw_gamepad_mask(Button::Start);
                self.raw_buttons &= !chord;
                self.pending_buttons &= !chord;
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq)]
enum NavSource {
    Button(Button),
    Stick(gilrs::Axis),
}

/// 同向输入共享连发计时，松开时只移除对应的设备和控件。
#[derive(Default)]
struct NavRepeat {
    held: Vec<(usize, NavSource, &'static str)>,
    next: Option<Instant>,
}

impl NavRepeat {
    fn update(
        &mut self,
        id: usize,
        source: NavSource,
        action: Option<&'static str>,
        now: Instant,
    ) -> Option<&'static str> {
        if self
            .held
            .iter()
            .any(|&(i, src, a)| i == id && src == source && Some(a) == action)
        {
            return None;
        }
        self.held.retain(|&(i, src, _)| i != id || src != source);
        let action = action?;
        let same = self.held.last().is_some_and(|h| h.2 == action);
        self.held.push((id, source, action));
        if same {
            return None;
        }
        self.next = Some(now + Duration::from_millis(320));
        Some(action)
    }

    fn stick(
        &mut self,
        id: usize,
        axis: gilrs::Axis,
        value: f32,
        dz: f32,
        now: Instant,
    ) -> Option<&'static str> {
        let (negative, positive) = match axis {
            gilrs::Axis::LeftStickX => ("left", "right"),
            gilrs::Axis::LeftStickY => ("down", "up"),
            _ => return None,
        };
        let source = NavSource::Stick(axis);
        let dir = if value < 0.0 { negative } else { positive };
        let held = self.held.contains(&(id, source, dir));
        let threshold = dz.max(0.2) * if held { 0.7 } else { 1.0 };
        self.update(id, source, (value.abs() >= threshold).then_some(dir), now)
    }

    fn due(&mut self, now: Instant) -> Option<&'static str> {
        let action = self.held.last()?.2;
        if now < self.next? {
            return None;
        }
        self.next = Some(now + Duration::from_millis(120));
        Some(action)
    }

    fn clear(&mut self) {
        self.held.clear();
        self.next = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectedPadMeta {
    pub uuid_key: String,
    pub name: String,
    pub supports_rumble: bool,
    pub assigned_port: Option<u8>,
}

#[derive(Clone, Debug)]
struct ConnectedPadEntry {
    id: GamepadId,
    uuid_key: String,
    name: String,
    supports_rumble: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionInputMode {
    MouseHotkey,
    RightStickTilt,
    Combined,
}

impl MotionInputMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MouseHotkey => "mouse",
            Self::RightStickTilt => "right_stick",
            Self::Combined => "combined",
        }
    }

    pub fn from_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "right_stick" | "stick" => Self::RightStickTilt,
            "combined" | "both" => Self::Combined,
            _ => Self::MouseHotkey,
        }
    }
}

/// 预留物理陀螺仪/加速度计扩展接口（未来可直接接入 DualSense / Switch Pro HID 传感器）。
pub trait HardwareMotionSource: Send + Sync {
    fn poll_sensor(&self) -> Option<SensorState>;
}

struct MotionEngine {
    mode: MotionInputMode,
    sensitivity: f32,
    mouse_tilt_held: bool,
    mouse_tilt_xy: (f32, f32),
    prev_tilt_xy: (f32, f32),
    right_stick_tilt_active: bool,
    shake_ticks: u8,
    hw_source: Option<Box<dyn HardwareMotionSource>>,
    current: [SensorState; MAX_CONTROLLER_PORTS],
}

impl Default for MotionEngine {
    fn default() -> Self {
        Self {
            mode: MotionInputMode::MouseHotkey,
            sensitivity: 1.0,
            mouse_tilt_held: false,
            mouse_tilt_xy: (0.0, 0.0),
            prev_tilt_xy: (0.0, 0.0),
            right_stick_tilt_active: false,
            shake_ticks: 0,
            hw_source: None,
            current: [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS],
        }
    }
}

impl MotionEngine {
    fn right_stick_as_motion(&self) -> bool {
        self.right_stick_tilt_active || matches!(self.mode, MotionInputMode::RightStickTilt)
    }

    fn recenter(&mut self) {
        self.mouse_tilt_xy = (0.0, 0.0);
        self.prev_tilt_xy = (0.0, 0.0);
        self.mouse_tilt_held = false;
        self.shake_ticks = 0;
        self.current = [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS];
    }

    fn step(&mut self, slot0: PadSlotState, deadzone: f32) -> [SensorState; MAX_CONTROLLER_PORTS] {
        let mut s = self
            .hw_source
            .as_ref()
            .and_then(|hw| hw.poll_sensor())
            .unwrap_or_else(|| {
                let (mut tx, mut ty) = (0.0f32, 0.0f32);
                if self.mouse_tilt_held
                    && matches!(
                        self.mode,
                        MotionInputMode::MouseHotkey | MotionInputMode::Combined
                    )
                {
                    tx += self.mouse_tilt_xy.0;
                    ty += self.mouse_tilt_xy.1;
                }
                if self.right_stick_as_motion() {
                    let dz = deadzone.clamp(0.05, 0.85);
                    let rx = if slot0.rx.abs() > dz { slot0.rx } else { 0.0 };
                    let ry = if slot0.ry.abs() > dz { slot0.ry } else { 0.0 };
                    tx += rx;
                    ty -= ry;
                }
                tx = tx.clamp(-1.0, 1.0);
                ty = ty.clamp(-1.0, 1.0);
                let sens = self.sensitivity.clamp(0.3, 2.5);
                let vx = tx - self.prev_tilt_xy.0;
                let vy = ty - self.prev_tilt_xy.1;
                self.prev_tilt_xy = (tx, ty);
                let accel_x = (tx * 9.81 * sens).clamp(-19.62, 19.62);
                let accel_z = (ty * 9.81 * sens).clamp(-19.62, 19.62);
                let accel_y = (9.81 * (1.0 - 0.35 * (tx.abs() + ty.abs()).min(1.0))).max(0.5);
                let gyro_x = (vy * 4.5 * sens).clamp(-8.0, 8.0);
                let gyro_y = (vx * 4.5 * sens).clamp(-8.0, 8.0);
                [accel_x, accel_y, accel_z, gyro_x, gyro_y, 0.0]
            });

        if self.shake_ticks > 0 {
            let phase = if self.shake_ticks % 2 == 0 { 1.0 } else { -1.0 };
            let strength = 15.0 * self.sensitivity.clamp(0.5, 2.0) * phase;
            s[0] += strength;
            s[1] += strength.abs() * 0.6;
            s[4] += phase * 5.0;
            self.shake_ticks -= 1;
        }
        self.current[0] = s;
        self.current
    }
}

fn format_pad_uuid(raw: [u8; 16]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(32);
    for b in raw {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn empty_binding_map() -> &'static BTreeMap<String, String> {
    static EMPTY: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    EMPTY.get_or_init(BTreeMap::new)
}

/// 将物理摇杆浮点轴 `[-1.0, 1.0]` 按死区重映射为 Libretro `i16` 模拟值。
/// Libretro Y 轴约定与 `gilrs` 相反（`gilrs` 上正下负 → Libretro 上负下正），通过 `invert_y` 翻转。
pub fn normalize_axis_with_deadzone(raw: f32, deadzone: f32, invert_y: bool) -> i16 {
    let clamped = raw.clamp(-1.0, 1.0);
    let dz = deadzone.clamp(0.0, 0.95);
    let mag = clamped.abs();
    if mag <= dz {
        return 0;
    }
    let scaled = ((mag - dz) / (1.0 - dz)).clamp(0.0, 1.0) * f32::from(i16::MAX);
    let signed = if clamped < 0.0 { -scaled } else { scaled };
    let oriented = if invert_y { -signed } else { signed };
    oriented
        .round()
        .clamp(f32::from(i16::MIN + 1), f32::from(i16::MAX)) as i16
}

pub struct InputPoller {
    gilrs: Option<Gilrs>,
    pad_slots: [PadSlotState; MAX_CONTROLLER_PORTS],
    connected_pads: Vec<ConnectedPadEntry>,
    port_assignments: [String; MAX_CONTROLLER_PORTS],
    keyboard_port: Option<u8>,
    ui_pad_scope: String,
    last_active_pad_uuid: Option<String>,
    held_keys: BTreeMap<String, u32>,
    virtual_buttons: u16,
    pending_kb: u32,
    pending_virt: u16,
    stylus: Option<PointerInput>,
    tap: Option<PointerInput>,
    ui_repeat: NavRepeat,
    pause_requested: bool,
    deadzone: f32,
    scoped_keys: BTreeMap<String, BTreeMap<String, String>>,
    scoped_pads: BTreeMap<String, BTreeMap<String, String>>,
    active_platform: String,
    keyboard_passthrough: bool,
    flash_pad_keys: std::collections::BTreeSet<String>,
    last_p1_pad_virt_buttons: u16,
    motion: MotionEngine,
    rumble_enabled: bool,
    suppress_keyboard_callback: bool,
    port_rumbles: [(u16, u16); MAX_CONTROLLER_PORTS],
    port_rumble_effects: [Mutex<Option<Effect>>; MAX_CONTROLLER_PORTS],
    port_rumble_refreshed_at: [Option<Instant>; MAX_CONTROLLER_PORTS],
}

impl InputPoller {
    pub fn new() -> Self {
        let mut poller = Self {
            gilrs: Gilrs::new().ok(),
            pad_slots: [PadSlotState::default(); MAX_CONTROLLER_PORTS],
            connected_pads: Vec::new(),
            port_assignments: std::array::from_fn(|_| String::new()),
            keyboard_port: Some(0),
            ui_pad_scope: "any".to_owned(),
            last_active_pad_uuid: None,
            held_keys: BTreeMap::new(),
            virtual_buttons: 0,
            pending_kb: 0,
            pending_virt: 0,
            stylus: None,
            tap: None,
            ui_repeat: NavRepeat::default(),
            pause_requested: false,
            deadzone: 0.35,
            scoped_keys: BTreeMap::new(),
            scoped_pads: BTreeMap::new(),
            active_platform: String::new(),
            keyboard_passthrough: false,
            flash_pad_keys: std::collections::BTreeSet::new(),
            last_p1_pad_virt_buttons: 0,
            motion: MotionEngine::default(),
            rumble_enabled: true,
            suppress_keyboard_callback: false,
            port_rumbles: [(0, 0); MAX_CONTROLLER_PORTS],
            port_rumble_effects: std::array::from_fn(|_| Mutex::new(None)),
            port_rumble_refreshed_at: [None; MAX_CONTROLLER_PORTS],
        };
        poller.sync_connected_pads();
        poller
    }

    pub(super) fn new_headless() -> Self {
        Self {
            gilrs: None,
            pad_slots: [PadSlotState::default(); MAX_CONTROLLER_PORTS],
            connected_pads: Vec::new(),
            port_assignments: std::array::from_fn(|_| String::new()),
            keyboard_port: Some(0),
            ui_pad_scope: "any".to_owned(),
            last_active_pad_uuid: None,
            held_keys: BTreeMap::new(),
            virtual_buttons: 0,
            pending_kb: 0,
            pending_virt: 0,
            stylus: None,
            tap: None,
            ui_repeat: NavRepeat::default(),
            pause_requested: false,
            deadzone: 0.35,
            scoped_keys: BTreeMap::new(),
            scoped_pads: BTreeMap::new(),
            active_platform: String::new(),
            keyboard_passthrough: false,
            flash_pad_keys: std::collections::BTreeSet::new(),
            last_p1_pad_virt_buttons: 0,
            motion: MotionEngine::default(),
            rumble_enabled: true,
            suppress_keyboard_callback: false,
            port_rumbles: [(0, 0); MAX_CONTROLLER_PORTS],
            port_rumble_effects: std::array::from_fn(|_| Mutex::new(None)),
            port_rumble_refreshed_at: [None; MAX_CONTROLLER_PORTS],
        }
    }

    pub fn set_suppress_keyboard_callback(&mut self, suppress: bool) {
        self.suppress_keyboard_callback = suppress;
    }

    pub fn set_keyboard_passthrough(&mut self, enabled: bool) {
        self.keyboard_passthrough = enabled;
    }

    pub fn keyboard_passthrough(&self) -> bool {
        self.keyboard_passthrough
    }

    pub fn set_rumble_enabled(&mut self, enabled: bool) {
        self.rumble_enabled = enabled;
        if !enabled {
            self.set_port_rumbles([(0, 0); MAX_CONTROLLER_PORTS]);
        }
    }

    pub fn rumble_state(&self) -> (u16, u16) {
        if self.rumble_enabled {
            self.port_rumbles[0]
        } else {
            (0, 0)
        }
    }

    pub fn port_rumble_states(&self) -> [(u16, u16); MAX_CONTROLLER_PORTS] {
        if self.rumble_enabled {
            self.port_rumbles
        } else {
            [(0, 0); MAX_CONTROLLER_PORTS]
        }
    }

    fn stop_port_rumble(&self, port: usize) {
        if let Some(mtx) = self.port_rumble_effects.get(port) {
            if let Ok(mut guard) = mtx.lock() {
                if let Some(effect) = guard.take() {
                    let _ = effect.stop();
                }
            }
        }
    }

    pub fn stop_active_rumble(&self) {
        for port in 0..MAX_CONTROLLER_PORTS {
            self.stop_port_rumble(port);
        }
    }

    pub fn set_rumble(&mut self, strong: u16, weak: u16) {
        self.set_port_rumbles([(strong, weak), (0, 0), (0, 0), (0, 0)]);
    }

    pub fn set_port_rumbles(&mut self, rumbles: [(u16, u16); MAX_CONTROLLER_PORTS]) {
        for (port, &raw_target) in rumbles.iter().enumerate() {
            let target = if self.rumble_enabled {
                raw_target
            } else {
                (0, 0)
            };
            if target == (0, 0) {
                self.stop_port_rumble(port);
                self.port_rumbles[port] = (0, 0);
                self.port_rumble_refreshed_at[port] = None;
                continue;
            }
            let changed = self.port_rumbles[port] != target;
            let stale = self.port_rumble_refreshed_at[port]
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(180));
            if !changed && !stale {
                continue;
            }
            self.stop_port_rumble(port);
            self.port_rumbles[port] = target;
            self.port_rumble_refreshed_at[port] = Some(Instant::now());

            let Some(gilrs) = self.gilrs.as_mut() else {
                continue;
            };
            let target_ids: Vec<GamepadId> = if let Some(id) = self.pad_slots[port].id {
                gilrs
                    .connected_gamepad(id)
                    .filter(|gp| gp.is_ff_supported())
                    .map(|_| vec![id])
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            if target_ids.is_empty() {
                continue;
            }
            let dur = Ticks::from_ms(300);
            let scheduling = Replay {
                after: Ticks::from_ms(0),
                play_for: dur,
                with_delay: Ticks::from_ms(0),
            };
            let mut builder = EffectBuilder::new();
            if target.0 > 0 {
                builder.add_effect(BaseEffect {
                    kind: BaseEffectType::Strong {
                        magnitude: target.0,
                    },
                    scheduling,
                    envelope: Default::default(),
                });
            }
            if target.1 > 0 {
                builder.add_effect(BaseEffect {
                    kind: BaseEffectType::Weak {
                        magnitude: target.1,
                    },
                    scheduling,
                    envelope: Default::default(),
                });
            }
            if let Ok(effect) = builder
                .repeat(Repeat::For(dur))
                .gamepads(&target_ids)
                .finish(gilrs)
            {
                let _ = effect.play();
                if let Ok(mut guard) = self.port_rumble_effects[port].lock() {
                    *guard = Some(effect);
                }
            }
        }
    }

    pub fn test_rumble_port(&mut self, port: usize) {
        if port >= MAX_CONTROLLER_PORTS {
            return;
        }
        let mut rumbles = [(0u16, 0u16); MAX_CONTROLLER_PORTS];
        rumbles[port] = (46_000, 28_000);
        self.set_port_rumbles(rumbles);
    }

    pub fn set_deadzone(&mut self, pct: u32) {
        self.deadzone = (pct.clamp(10, 80) as f32) / 100.0;
    }

    pub fn set_scoped_bindings(
        &mut self,
        keys: BTreeMap<String, BTreeMap<String, String>>,
        pads: BTreeMap<String, BTreeMap<String, String>>,
    ) {
        if self.scoped_pads != pads {
            self.ui_repeat.clear();
        }
        self.scoped_keys = keys;
        self.scoped_pads = pads;
    }

    pub fn set_port_assignments(&mut self, assignments: [String; MAX_CONTROLLER_PORTS]) {
        if self.port_assignments != assignments {
            self.ui_repeat.clear();
        }
        self.port_assignments = assignments;
        self.sync_connected_pads();
        self.reconcile_port_slots();
    }

    pub fn port_assignments(&self) -> &[String; MAX_CONTROLLER_PORTS] {
        &self.port_assignments
    }

    pub fn set_keyboard_port(&mut self, port: Option<u8>) {
        self.keyboard_port = port.filter(|&p| usize::from(p) < MAX_CONTROLLER_PORTS);
    }

    pub fn keyboard_port(&self) -> Option<u8> {
        self.keyboard_port
    }

    pub fn set_ui_pad_scope(&mut self, scope: &str) {
        if !self.ui_pad_scope.eq_ignore_ascii_case(scope) {
            self.ui_repeat.clear();
        }
        self.ui_pad_scope = if scope.eq_ignore_ascii_case("p1") {
            "p1".to_owned()
        } else {
            "any".to_owned()
        };
    }

    pub fn set_motion_mode(&mut self, mode: MotionInputMode) {
        self.motion.mode = mode;
    }

    pub fn motion_mode(&self) -> MotionInputMode {
        self.motion.mode
    }

    pub fn set_motion_sensitivity(&mut self, sensitivity: f32) {
        self.motion.sensitivity = sensitivity.clamp(0.3, 2.5);
    }

    pub fn motion_sensitivity(&self) -> f32 {
        self.motion.sensitivity
    }

    pub fn set_mouse_tilt_active(&mut self, active: bool) {
        self.motion.mouse_tilt_held = active;
        if !active {
            self.motion.mouse_tilt_xy = (0.0, 0.0);
        }
    }

    pub fn set_mouse_tilt_pos(&mut self, x: f32, y: f32) {
        if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            self.motion.mouse_tilt_xy = ((x - 0.5) * 2.0, (y - 0.5) * 2.0);
        }
    }

    pub fn toggle_right_stick_tilt(&mut self) -> bool {
        self.motion.right_stick_tilt_active = !self.motion.right_stick_tilt_active;
        self.motion.right_stick_tilt_active
    }

    pub fn set_right_stick_tilt_active(&mut self, active: bool) {
        self.motion.right_stick_tilt_active = active;
    }

    pub fn is_right_stick_tilt_active(&self) -> bool {
        self.motion.right_stick_as_motion()
    }

    pub fn trigger_shake(&mut self) {
        self.motion.shake_ticks = 10;
    }

    pub fn recenter_motion(&mut self) {
        self.motion.recenter();
    }

    pub fn set_hardware_motion_source(&mut self, source: Option<Box<dyn HardwareMotionSource>>) {
        self.motion.hw_source = source;
    }

    pub fn step_motion(&mut self) -> [SensorState; MAX_CONTROLLER_PORTS] {
        self.motion.step(self.pad_slots[0], self.deadzone)
    }

    pub fn sensor_states(&self) -> [SensorState; MAX_CONTROLLER_PORTS] {
        self.motion.current
    }

    pub fn set_active_platform(&mut self, platform: impl Into<String>) {
        self.active_platform = platform.into();
        self.keyboard_passthrough =
            crate::keymap::default_keyboard_passthrough(&self.active_platform);
        self.flash_pad_keys.clear();
        self.last_p1_pad_virt_buttons = 0;
    }

    pub fn set_virtual_button(&mut self, bit: u8, pressed: bool) {
        if bit < 16 {
            let mask = 1u16 << bit;
            if pressed {
                self.virtual_buttons |= mask;
                self.pending_virt |= mask;
            } else {
                self.virtual_buttons &= !mask;
            }
        }
    }

    fn sync_connected_pads(&mut self) {
        let Some(gilrs) = self.gilrs.as_ref() else {
            return;
        };
        let mut live_ids: Vec<(GamepadId, String, String, bool)> = Vec::new();
        for (id, gp) in gilrs.gamepads() {
            if !gp.is_connected() {
                continue;
            }
            live_ids.push((
                id,
                format_pad_uuid(gp.uuid()),
                gp.name().to_owned(),
                gp.is_ff_supported(),
            ));
        }
        // 保留仍在线设备已有 uuid_key，确保断连重插或拔掉另一只同名手柄时不串号。
        self.connected_pads
            .retain(|entry| live_ids.iter().any(|(id, ..)| *id == entry.id));
        for (id, base_uuid, name, ff) in live_ids {
            if let Some(existing) = self.connected_pads.iter_mut().find(|e| e.id == id) {
                existing.name = name;
                existing.supports_rumble = ff;
                continue;
            }
            let mut idx = 1usize;
            let uuid_key = loop {
                let candidate = format!("{base_uuid}#{idx}");
                if !self
                    .connected_pads
                    .iter()
                    .any(|e| e.uuid_key == candidate)
                {
                    break candidate;
                }
                idx += 1;
            };
            self.connected_pads.push(ConnectedPadEntry {
                id,
                uuid_key,
                name,
                supports_rumble: ff,
            });
        }
        self.reconcile_port_slots();
    }

    fn reconcile_port_slots(&mut self) {
        let prev = self.pad_slots;
        let mut next = [PadSlotState::default(); MAX_CONTROLLER_PORTS];
        let mut used_ids: Vec<GamepadId> = Vec::new();

        // 第一轮：优先兑现用户在 port_assignments 指定的 UUID → P1..P4 映射。
        for port in 0..MAX_CONTROLLER_PORTS {
            let want = self.port_assignments[port].trim();
            if want.is_empty() {
                continue;
            }
            if let Some(entry) = self
                .connected_pads
                .iter()
                .find(|e| e.uuid_key == want && !used_ids.contains(&e.id))
            {
                let old = prev
                    .iter()
                    .find(|s| s.id == Some(entry.id))
                    .copied()
                    .unwrap_or_default();
                next[port] = PadSlotState {
                    id: Some(entry.id),
                    ..old
                };
                used_ids.push(entry.id);
            }
        }

        // 第二轮：未指定固定槽位的新插入手柄，顺次填入首个空闲端口。
        for entry in &self.connected_pads {
            if used_ids.contains(&entry.id) {
                continue;
            }
            if let Some(free_port) = next.iter().position(|s| s.id.is_none()) {
                let old = prev
                    .iter()
                    .find(|s| s.id == Some(entry.id))
                    .copied()
                    .unwrap_or_default();
                next[free_port] = PadSlotState {
                    id: Some(entry.id),
                    ..old
                };
                used_ids.push(entry.id);
            }
        }
        self.ui_repeat.held.retain(|&(id, _, _)| {
            if self.ui_pad_scope == "p1" {
                next[0].id.map(usize::from) == Some(id)
            } else {
                self.connected_pads
                    .iter()
                    .any(|pad| usize::from(pad.id) == id)
            }
        });
        self.pad_slots = next;
    }

    pub fn connected_pads(&mut self) -> Vec<ConnectedPadMeta> {
        self.sync_connected_pads();
        self.connected_pads
            .iter()
            .map(|e| ConnectedPadMeta {
                uuid_key: e.uuid_key.clone(),
                name: e.name.clone(),
                supports_rumble: e.supports_rumble,
                assigned_port: self
                    .pad_slots
                    .iter()
                    .position(|s| s.id == Some(e.id))
                    .map(|p| p as u8),
            })
            .collect()
    }

    pub fn assign_pad_to_port(&mut self, uuid_key: &str, target_port: Option<u8>) {
        self.sync_connected_pads();
        for slot in &mut self.port_assignments {
            if slot == uuid_key {
                slot.clear();
            }
        }
        if let Some(p) = target_port.filter(|&p| usize::from(p) < MAX_CONTROLLER_PORTS) {
            self.port_assignments[usize::from(p)] = uuid_key.to_owned();
        }
        self.reconcile_port_slots();
    }

    pub fn swap_p1_p2(&mut self) {
        self.sync_connected_pads();
        for port in 0..2 {
            if self.port_assignments[port].is_empty() {
                if let Some(id) = self.pad_slots[port].id {
                    if let Some(entry) = self.connected_pads.iter().find(|e| e.id == id) {
                        self.port_assignments[port] = entry.uuid_key.clone();
                    }
                }
            }
        }
        self.port_assignments.swap(0, 1);
        self.reconcile_port_slots();
    }

    pub fn last_active_pad_uuid(&self) -> Option<&str> {
        self.last_active_pad_uuid.as_deref()
    }

    /// 手柄是否连接（设置页状态徽章）。
    pub fn has_gamepad(&self) -> bool {
        !self.connected_pads.is_empty()
            || self
                .gilrs
                .as_ref()
                .map(|gilrs| gilrs.gamepads().any(|(_, gp)| gp.is_connected()))
                .unwrap_or(false)
    }

    /// P1（或首个已连接手柄）名称（设置页与提示展示）。
    pub fn gamepad_name(&self) -> Option<String> {
        if let Some(p1_id) = self.pad_slots[0].id {
            if let Some(entry) = self.connected_pads.iter().find(|e| e.id == p1_id) {
                return Some(entry.name.clone());
            }
        }
        self.connected_pads
            .first()
            .map(|e| e.name.clone())
            .or_else(|| {
                self.gilrs.as_ref().and_then(|gilrs| {
                    gilrs
                        .gamepads()
                        .find(|(_, gp)| gp.is_connected())
                        .map(|(_, pad)| pad.name().to_owned())
                })
            })
    }

    fn ui_button_action(&self, button: Button) -> Option<&'static str> {
        let code = gamepad_button_code(button)?;
        let overrides = self
            .scoped_pads
            .get(crate::keymap::SCOPE_UI)
            .unwrap_or_else(|| empty_binding_map());
        crate::keymap::resolve_ui_pad_action(code, overrides)
    }

    fn pump_gamepad_events(&mut self, emit_ui_actions: bool) -> Vec<&'static str> {
        use gilrs::{Axis, EventType};

        let mut events = Vec::new();
        let mut topology_changed = false;
        if let Some(gilrs) = &mut self.gilrs {
            while let Some(event) = gilrs.next_event() {
                if matches!(event.event, EventType::Connected | EventType::Disconnected) {
                    topology_changed = true;
                }
                events.push(event);
            }
        }
        if topology_changed {
            self.sync_connected_pads();
        }
        let now = Instant::now();
        let mut actions: Vec<&'static str> = Vec::new();
        for event in events {
            if topology_changed && !self.connected_pads.iter().any(|pad| pad.id == event.id) {
                continue;
            }
            match event.event {
                EventType::ButtonPressed(button, _) => {
                    if let Some(entry) = self.connected_pads.iter().find(|e| e.id == event.id) {
                        self.last_active_pad_uuid = Some(entry.uuid_key.clone());
                    }
                    let slot_idx = self.slot_index_for_pad(event.id);
                    if let Some(slot_idx) = slot_idx {
                        self.pause_requested |=
                            self.pad_slots[slot_idx].press(button, !emit_ui_actions, slot_idx == 0);
                    }
                    let allow_ui = self.ui_pad_scope != "p1" || slot_idx == Some(0);
                    if emit_ui_actions && allow_ui {
                        if let Some(action) = self.ui_button_action(button) {
                            if matches!(action, "left" | "right" | "up" | "down") {
                                actions.extend(self.ui_repeat.update(
                                    event.id.into(),
                                    NavSource::Button(button),
                                    Some(action),
                                    now,
                                ));
                            } else {
                                actions.push(action);
                            }
                        }
                    }
                }
                EventType::ButtonReleased(button, _) => {
                    let slot_idx = self.slot_index_for_pad(event.id);
                    if let Some(slot_idx) = slot_idx {
                        self.pad_slots[slot_idx].raw_buttons &= !raw_gamepad_mask(button);
                    }
                    if emit_ui_actions {
                        self.ui_repeat.update(
                            event.id.into(),
                            NavSource::Button(button),
                            None,
                            now,
                        );
                    }
                }
                EventType::AxisChanged(axis, value, _) => {
                    let slot_idx = self.slot_index_for_pad(event.id);
                    if let Some(slot_idx) = slot_idx {
                        let slot = &mut self.pad_slots[slot_idx];
                        match axis {
                            Axis::LeftStickX => slot.lx = value,
                            Axis::LeftStickY => slot.ly = value,
                            Axis::RightStickX => slot.rx = value,
                            Axis::RightStickY => slot.ry = value,
                            _ => {}
                        }
                    }
                    let allow_ui = self.ui_pad_scope != "p1" || slot_idx == Some(0);
                    if emit_ui_actions && allow_ui {
                        actions.extend(self.ui_repeat.stick(
                            event.id.into(),
                            axis,
                            value,
                            self.deadzone,
                            now,
                        ));
                    }
                }
                _ => {}
            }
        }
        if emit_ui_actions && actions.is_empty() {
            actions.extend(self.ui_repeat.due(now));
        }
        actions
    }

    /// 界面导航手柄动作（在非游戏页和暂停时调用；游戏页由 tick 消费同一事件队列）。
    /// 首次等待 320ms，再每 120ms 连发，并持续同步物理手柄插槽按下/松开状态防止恢复游戏时粘键。
    pub fn ui_gamepad_actions(&mut self) -> Vec<&'static str> {
        self.pump_gamepad_events(true)
    }

    pub fn take_pause_request(&mut self) -> bool {
        std::mem::take(&mut self.pause_requested)
    }

    pub fn clear_desktop(&mut self) {
        self.set_port_rumbles([(0, 0); MAX_CONTROLLER_PORTS]);
        self.ui_repeat.clear();
        for slot in &mut self.pad_slots {
            slot.raw_buttons = 0;
            slot.pending_buttons = 0;
            slot.lx = 0.0;
            slot.ly = 0.0;
            slot.rx = 0.0;
            slot.ry = 0.0;
        }
        self.pause_requested = false;
        if !self.suppress_keyboard_callback {
            for key in self.held_keys.keys() {
                crate::libretro::send_keyboard_event(false, key);
            }
            for key in &self.flash_pad_keys {
                if !self.held_keys.contains_key(key) {
                    crate::libretro::send_keyboard_event(false, key);
                }
            }
        }
        self.held_keys.clear();
        self.flash_pad_keys.clear();
        self.last_p1_pad_virt_buttons = 0;
        self.virtual_buttons = 0;
        self.pending_kb = 0;
        self.pending_virt = 0;
        self.cancel_touch();
        self.motion.recenter();
    }

    pub fn cancel_touch(&mut self) {
        self.stylus = None;
        self.tap = None;
    }

    pub fn touch(&mut self, x: f32, y: f32, down: bool) {
        // Slint 传递显示帧全区域归一化坐标 [0.0, 1.0]，统一映射为 libretro [-32767, 32767]。
        // 越界坐标（例如 (-1, -1) 或离开区域）表示指针已离开，清空状态。
        let in_bounds = (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
        let next = in_bounds.then(|| PointerInput {
            x: (x * 65534.0 - 32767.0).round().clamp(-32767.0, 32767.0) as i16,
            y: (y * 65534.0 - 32767.0).round().clamp(-32767.0, 32767.0) as i16,
            pressed: down,
        });
        self.stylus = next;
        if down {
            if let Some(pt) = next {
                self.tap = Some(pt);
            }
        }
    }

    /// 按测试与直传需要输入默认 "snes" 键盘或按活跃平台解析。
    pub fn set_keyboard_key(&mut self, key: &str, pressed: bool) {
        let scope = if self.active_platform.is_empty() {
            "snes".to_owned()
        } else {
            self.active_platform.clone()
        };
        self.set_keyboard_key_for(&scope, key, pressed);
    }

    /// 改键捕获模式：读取下一个按下的物理手柄键编码（清空普通导航缓冲）。
    pub fn poll_captured_gamepad_button(&mut self) -> Option<&'static str> {
        let mut topology_changed = false;
        let mut captured = None;
        if let Some(gilrs) = self.gilrs.as_mut() {
            while let Some(event) = gilrs.next_event() {
                if matches!(event.event, EventType::Connected | EventType::Disconnected) {
                    topology_changed = true;
                }
                if let EventType::ButtonPressed(button, _) = event.event {
                    if let Some(entry) = self.connected_pads.iter().find(|e| e.id == event.id) {
                        self.last_active_pad_uuid = Some(entry.uuid_key.clone());
                    }
                    if let Some(code) = gamepad_button_code(button) {
                        captured = Some(code);
                        break;
                    }
                }
            }
        }
        if topology_changed {
            self.sync_connected_pads();
        }
        self.ui_repeat.clear();
        captured
    }

    /// 联机暂停恢复前清空桌面键鼠、手柄锁存与导航连发，防止菜单按键渗入游戏帧。
    pub fn clear_for_netplay_resume(&mut self) {
        self.clear_desktop();
    }

    fn resolve_keyboard_callback_key(&self, platform: &str, raw_key: &str) -> String {
        if platform == "flash" {
            if self.keyboard_passthrough {
                if raw_key.len() == 1 && raw_key.is_ascii() {
                    return raw_key.to_owned();
                }
                return raw_key.to_ascii_lowercase();
            }
            let overrides = self
                .scoped_keys
                .get(platform)
                .unwrap_or_else(|| empty_binding_map());
            if let Some(mapped) = crate::keymap::resolve_flash_mapped_key(raw_key, overrides) {
                return mapped.to_owned();
            }
        }
        raw_key.to_ascii_lowercase()
    }

    /// 纯单核心键盘映射（互不继承全局/其它核心），并在允许时同步直传 core keyboard callback。
    /// 返回实际派发给核心键盘回调的归一化键名。
    pub fn set_keyboard_key_for(&mut self, platform: &str, key: &str, pressed: bool) -> String {
        let cb_key = self.resolve_keyboard_callback_key(platform, key);
        let lookup_key = key.to_ascii_lowercase();
        let passthrough_flash = platform == "flash" && self.keyboard_passthrough;
        if pressed {
            let bit = if passthrough_flash {
                0
            } else {
                let overrides = self
                    .scoped_keys
                    .get(platform)
                    .unwrap_or_else(|| empty_binding_map());
                crate::keymap::keyboard_mask(platform, &lookup_key, overrides)
            };
            self.pending_kb |= bit;
            if !self.suppress_keyboard_callback {
                crate::libretro::send_keyboard_event(true, &cb_key);
            }
            self.held_keys.insert(cb_key.clone(), bit);
        } else {
            self.held_keys.remove(&cb_key);
            if !self.suppress_keyboard_callback {
                crate::libretro::send_keyboard_event(false, &cb_key);
            }
        }
        cb_key
    }

    /// 将 Flash 平台上的物理手柄 / 虚拟按键状态边沿转换为 Ruffle 可识别的键盘事件列表。
    pub(crate) fn sync_flash_pad_keys(&mut self) -> Vec<(bool, String)> {
        let overrides = self
            .scoped_keys
            .get("flash")
            .unwrap_or_else(|| empty_binding_map());
        let mut desired = std::collections::BTreeSet::new();
        let buttons = self.last_p1_pad_virt_buttons;
        for bit in 0..16u8 {
            if (buttons & (1u16 << bit)) != 0 {
                if let Some(k) = crate::keymap::flash_key_for_bit(bit, overrides) {
                    desired.insert(k);
                }
            }
        }
        let mut events = Vec::new();
        for old in &self.flash_pad_keys {
            if !desired.contains(old)
                && !self
                    .held_keys
                    .keys()
                    .any(|hk| hk.eq_ignore_ascii_case(old))
            {
                events.push((false, old.clone()));
            }
        }
        for next in &desired {
            if !self.flash_pad_keys.contains(next)
                && !self
                    .held_keys
                    .keys()
                    .any(|hk| hk.eq_ignore_ascii_case(next))
            {
                events.push((true, next.clone()));
            }
        }
        self.flash_pad_keys = desired;
        events
    }

    pub(crate) fn drain_flash_pad_keys(&mut self) -> Vec<String> {
        std::mem::take(&mut self.flash_pad_keys).into_iter().collect()
    }

    pub fn netplay_port_inputs(
        &mut self,
        platform: &str,
    ) -> [retrobox_domain::netplay::NetplayPortInput; MAX_CONTROLLER_PORTS] {
        let ports = self.poll_ports(platform);
        std::array::from_fn(|i| retrobox_domain::netplay::NetplayPortInput {
            buttons: ports[i].buttons,
            lx: ports[i].lx,
            ly: ports[i].ly,
            rx: ports[i].rx,
            ry: ports[i].ry,
        })
    }

    pub(super) fn held_keys(&self) -> impl Iterator<Item = &str> {
        self.held_keys.keys().map(String::as_str)
    }

    fn slot_index_for_pad(&self, id: GamepadId) -> Option<usize> {
        // 热插拔已在整批事件前完成分配，不能让断开前的排队事件重新占用空端口。
        self.pad_slots.iter().position(|slot| slot.id == Some(id))
    }

    pub fn poll(&mut self) -> u16 {
        let platform = if self.active_platform.is_empty() {
            "snes".to_owned()
        } else {
            self.active_platform.clone()
        };
        self.poll_for(&platform)
    }

    pub fn poll_for(&mut self, platform: &str) -> u16 {
        self.poll_ports(platform)[0].buttons
    }

    pub fn poll_ports(
        &mut self,
        platform: &str,
    ) -> [crate::libretro::ControllerInput; MAX_CONTROLLER_PORTS] {
        let _ = self.pump_gamepad_events(false);

        let pad_overrides = self
            .scoped_pads
            .get(platform)
            .unwrap_or_else(|| empty_binding_map());
        let kb_extra = self
            .held_keys
            .values()
            .fold(std::mem::take(&mut self.pending_kb), |mask, bit| mask | bit);
        let virt_extra = self.virtual_buttons | std::mem::take(&mut self.pending_virt);
        let right_stick_as_motion = self.motion.right_stick_as_motion();
        let analog_to_dpad = !crate::keymap::core_profile(platform).has_analog_sticks;
        let stick_dz = self.deadzone.clamp(0.05, 0.85);
        let mut out =
            [crate::libretro::ControllerInput::default(); MAX_CONTROLLER_PORTS];
        for (idx, dst) in out.iter_mut().enumerate() {
            let slot = &mut self.pad_slots[idx];
            let raw = slot.raw_buttons | std::mem::take(&mut slot.pending_buttons);
            let mut pad_bits = resolve_gamepad_bits(platform, raw, pad_overrides);
            if analog_to_dpad {
                if slot.lx <= -stick_dz {
                    pad_bits |= 1 << crate::keymap::BIT_LEFT;
                } else if slot.lx >= stick_dz {
                    pad_bits |= 1 << crate::keymap::BIT_RIGHT;
                }
                if slot.ly >= stick_dz {
                    pad_bits |= 1 << crate::keymap::BIT_UP;
                } else if slot.ly <= -stick_dz {
                    pad_bits |= 1 << crate::keymap::BIT_DOWN;
                }
            }
            let kb_for_port = if self.keyboard_port == Some(idx as u8) {
                kb_extra
            } else {
                0
            };
            let virt_for_port = if idx == 0 { virt_extra } else { 0 };
            if idx == 0 {
                self.last_p1_pad_virt_buttons = pad_bits | virt_for_port;
            }
            dst.buttons = pad_bits | (kb_for_port as u16) | virt_for_port;
            dst.lx = normalize_axis_with_deadzone(slot.lx, self.deadzone, false);
            dst.ly = normalize_axis_with_deadzone(slot.ly, self.deadzone, true);
            if idx == 0 && right_stick_as_motion {
                dst.rx = 0;
                dst.ry = 0;
            } else {
                dst.rx = normalize_axis_with_deadzone(slot.rx, self.deadzone, false);
                dst.ry = normalize_axis_with_deadzone(slot.ry, self.deadzone, true);
            }
            // 键盘只接管正在操作的轴。右摇杆体感只消耗物理摇杆，键盘仍能转视角。
            if kb_for_port >> 16 != 0 {
                let mut directions = kb_for_port >> 16;
                for axis in [&mut dst.lx, &mut dst.ly, &mut dst.rx, &mut dst.ry] {
                    *axis = match directions & 3 {
                        1 => -i16::MAX,
                        2 => i16::MAX,
                        3 => 0,
                        _ => *axis,
                    };
                    directions >>= 2;
                }
            }
        }
        out
    }
}

fn resolve_gamepad_bits(
    platform: &str,
    raw_buttons: u16,
    overrides: &BTreeMap<String, String>,
) -> u16 {
    crate::keymap::resolve_scope_gamepad_bits(platform, raw_buttons, overrides)
}

fn pause_chord(buttons: u16, pressed: Button) -> bool {
    let chord = raw_gamepad_mask(Button::Select) | raw_gamepad_mask(Button::Start);
    pressed == Button::Mode || buttons & chord == chord
}

fn gamepad_button_code(button: Button) -> Option<&'static str> {
    Some(match button {
        Button::South => "south",
        Button::East => "east",
        Button::Select => "select",
        Button::Start => "start",
        Button::DPadUp => "dpad_up",
        Button::DPadDown => "dpad_down",
        Button::DPadLeft => "dpad_left",
        Button::DPadRight => "dpad_right",
        Button::West => "west",
        Button::North => "north",
        Button::LeftTrigger => "l1",
        Button::RightTrigger => "r1",
        Button::LeftTrigger2 => "l2",
        Button::RightTrigger2 => "r2",
        Button::LeftThumb => "l3",
        Button::RightThumb => "r3",
        _ => return None,
    })
}

fn raw_gamepad_mask(button: Button) -> u16 {
    button_bit(button)
}

fn button_bit(button: Button) -> u16 {
    match button {
        Button::South => 1 << 8,
        Button::East => 1 << 0,
        Button::Select => 1 << 2,
        Button::Start => 1 << 3,
        Button::DPadUp => 1 << 4,
        Button::DPadDown => 1 << 5,
        Button::DPadLeft => 1 << 6,
        Button::DPadRight => 1 << 7,
        Button::West => 1 << 1,
        Button::North => 1 << 9,
        Button::LeftTrigger => 1 << 10,
        Button::RightTrigger => 1 << 11,
        Button::LeftTrigger2 => 1 << 12,
        Button::RightTrigger2 => 1 << 13,
        Button::LeftThumb => 1 << 14,
        Button::RightThumb => 1 << 15,
        _ => 0,
    }
}


impl InputPoller {
    pub(super) fn take_pointer(&mut self) -> Option<PointerInput> {
        self.tap.take().or(self.stylus)
    }
}

#[test]
fn quick_input_survives_one_frame_and_clears() {
    assert!(!pause_chord(button_bit(Button::Start), Button::Start));
    assert!(pause_chord(button_bit(Button::Start) | button_bit(Button::Select), Button::Select));
    assert!(pause_chord(0, Button::Mode));
    let mut input = InputPoller::new_headless();
    for (key, bit) in [("enter", 3), ("q", 10), ("e", 11), ("x", 0)] {
        input.set_keyboard_key(key, true);
        assert_eq!(input.poll(), 1 << bit);
        input.set_keyboard_key(key, false);
        assert_eq!(input.poll(), 0);
    }
    input.set_keyboard_key("J", true);
    input.set_keyboard_key("j", false);
    assert_eq!(input.poll(), 1 << 8);
    assert_eq!(input.poll(), 0);
    input.touch(0.5, 0.5, true);
    input.touch(0.5, 0.5, false);
    assert_eq!(
        input.tap.take(),
        Some(PointerInput {
            x: 0,
            y: 0,
            pressed: true
        })
    );
    assert_eq!(
        input.stylus,
        Some(PointerInput {
            x: 0,
            y: 0,
            pressed: false
        })
    );
    input.touch(0.0, 0.75, true);
    assert_eq!(
        input.stylus,
        Some(PointerInput {
            x: -32767,
            y: 16384,
            pressed: true
        })
    );
    input.touch(-1.0, -1.0, false);
    assert_eq!(input.stylus, None);
    input.touch(1.1, 0.5, true);
    assert_eq!(input.stylus, None);
    input.touch(0.5, 0.9, true);
    input.cancel_touch();
    assert_eq!(input.take_pointer(), None);
    input.set_keyboard_key("up", true);
    input.clear_desktop();
    assert_eq!(input.poll(), 0);
}
#[test]
fn platform_key_defaults_and_unsupported_save_state() {
    let mut input = InputPoller::new_headless();
    // PS2 平台专属：1 = L2（bit 12）
    input.set_keyboard_key_for("ps2", "1", true);
    assert_eq!(input.poll(), 1 << 12);
    input.set_keyboard_key_for("ps2", "1", false);
    assert_eq!(input.poll(), 0);
    // NES 没有 L2 概念，数字键不应映射到 joypad 位
    input.set_keyboard_key_for("nes", "1", true);
    assert_eq!(input.poll(), 0);
    input.set_keyboard_key_for("nes", "1", false);
    input.clear_desktop();

    // 无游戏时 Runtime 报告不支持即时存档（退出流程走直接退出分支）
    let rt = Runtime::new_headless(|_| Err("no core".into()));
    assert!(!rt.supports_save_state());
}

#[test]
fn per_platform_gamepad_and_keyboard_bindings_apply_independently() {
    let mut input = InputPoller::new_headless();
    let mut scoped_keys = BTreeMap::new();
    let mut arcade_keys = BTreeMap::new();
    arcade_keys.insert("a".into(), "space".into());
    scoped_keys.insert("arcade".into(), arcade_keys);
    let mut ui_keys = BTreeMap::new();
    ui_keys.insert("a".into(), "f9".into());
    scoped_keys.insert(crate::keymap::SCOPE_UI.into(), ui_keys);

    let mut scoped_pads = BTreeMap::new();
    let mut n64_pad = BTreeMap::new();
    n64_pad.insert("b".into(), "east".into()); // N64 A (BIT_B) <- physical East
    n64_pad.insert("a".into(), "north".into()); // 释放默认 east 给 b
    scoped_pads.insert("n64".into(), n64_pad);

    input.set_scoped_bindings(scoped_keys, scoped_pads);

    // 模拟按下物理手柄 South (BIT_A=8), East (BIT_B=0) 与 L2 (BIT_L2=12)
    input.pad_slots[0].raw_buttons = button_bit(Button::South) | button_bit(Button::LeftTrigger2);
    // NES 独立默认：Nintendo 菱形 A=East, B=South, 且无 L2 → South 映射 BIT_B (0), 不受 UI 或其它核心影响
    assert_eq!(input.poll_for("nes"), 1 << 0);
    // PS2 独立默认：Cross (BIT_B) = South, L2 = L2 → South(0) + L2(12)
    assert_eq!(input.poll_for("ps2"), (1 << 0) | (1 << 12));
    // N64 使用自身自定义：physical East -> BIT_B (0), South 未被 n64 分配，L2 -> L2 (12)
    input.pad_slots[0].raw_buttons = button_bit(Button::East) | button_bit(Button::LeftTrigger2);
    assert_eq!(input.poll_for("n64"), (1 << 0) | (1 << 12));

    // 键盘同理：Arcade 自定义 space -> A (bit 8)；NES 不继承 Arcade 或 UI
    input.pad_slots[0].raw_buttons = 0;
    input.set_keyboard_key_for("arcade", "space", true);
    assert_eq!(input.poll_for("arcade"), 1 << 8);
    input.set_keyboard_key_for("arcade", "space", false);
    input.set_keyboard_key_for("nes", "space", true);
    assert_eq!(input.poll_for("nes"), 0);
    input.set_keyboard_key_for("nes", "space", false);
    input.set_keyboard_key_for("nes", "j", true);
    assert_eq!(input.poll_for("nes"), 1 << 8);
}

#[test]
fn normalize_axis_applies_deadzone_and_inverts_libretro_y_axis() {
    assert_eq!(normalize_axis_with_deadzone(0.20, 0.35, false), 0);
    assert_eq!(normalize_axis_with_deadzone(-0.35, 0.35, true), 0);
    // Full X tilt: +1.0 -> +32767, -1.0 -> -32767
    assert_eq!(normalize_axis_with_deadzone(1.0, 0.35, false), i16::MAX);
    assert_eq!(normalize_axis_with_deadzone(-1.0, 0.35, false), -i16::MAX);
    // Full Y tilt (gilrs +1.0 up -> Libretro -32767 up; -1.0 down -> +32767 down)
    assert_eq!(normalize_axis_with_deadzone(1.0, 0.35, true), -i16::MAX);
    assert_eq!(normalize_axis_with_deadzone(-1.0, 0.35, true), i16::MAX);
    // Mid-range rescaled smoothly above deadzone rather than snapping immediately.
    let mid = normalize_axis_with_deadzone(0.675, 0.35, false);
    assert!(
        (15_500..=17_200).contains(&mid),
        "expected ~0.5x max magnitude after deadzone rescaling, got {mid}"
    );
}

#[test]
fn input_poller_routes_dual_sticks_and_keyboard_per_port() {
    let mut poller = InputPoller::new_headless();
    poller.pad_slots[0].lx = 1.0;
    poller.pad_slots[0].ly = 1.0; // gilrs up
    poller.pad_slots[0].rx = -1.0;
    poller.pad_slots[0].ry = -1.0; // gilrs down
    poller.pad_slots[1].raw_buttons = button_bit(Button::South); // P2 South -> WiiU B (bit 0)
    poller.pad_slots[1].rx = 1.0;
    poller.set_keyboard_key_for("wiiu", "j", true); // A on P1 by default

    let ports = poller.poll_ports("wiiu");
    assert_eq!(ports[0].buttons, 1 << 8);
    assert_eq!((ports[0].lx, ports[0].ly), (i16::MAX, -i16::MAX));
    assert_eq!((ports[0].rx, ports[0].ry), (-i16::MAX, i16::MAX));
    assert_eq!(ports[1].buttons, 1 << 0);
    assert_eq!((ports[1].rx, ports[1].ry), (i16::MAX, 0));
    assert_eq!(ports[2].buttons, 0);
    assert_eq!(ports[3].buttons, 0);

    // 切换键盘输出到 P2 (index=1)，并验证 P1 不再收到键盘按键
    poller.set_keyboard_port(Some(1));
    let p2_ports = poller.poll_ports("wiiu");
    assert_eq!(p2_ports[0].buttons, 0);
    assert_eq!(p2_ports[1].buttons, (1 << 0) | (1 << 8));

    // 禁用键盘注入后两者均为空
    poller.set_keyboard_port(None);
    let no_kb = poller.poll_ports("wiiu");
    assert_eq!(no_kb[0].buttons, 0);
    assert_eq!(no_kb[1].buttons, 1 << 0);
}

#[test]
fn motion_engine_mouse_hotkey_right_stick_tilt_and_shake() {
    let mut poller = InputPoller::new_headless();
    poller.set_motion_mode(MotionInputMode::MouseHotkey);
    poller.set_mouse_tilt_active(true);
    poller.set_mouse_tilt_pos(1.0, 0.25); // tilt +X, -Y
    let s = poller.step_motion();
    assert!(s[0][0] > 5.0, "expected positive accel X on right tilt: {:?}", s[0]);
    assert!(s[0][2] < -2.0, "expected negative accel Z on top tilt: {:?}", s[0]);

    // 切换为右摇杆体感模式后，右摇杆倾斜驱动传感器且不再透传普通 rx/ry
    poller.set_mouse_tilt_active(false);
    poller.set_motion_mode(MotionInputMode::RightStickTilt);
    poller.pad_slots[0].rx = 0.85;
    poller.pad_slots[0].ry = -0.8;
    let ports = poller.poll_ports("wiiu");
    assert_eq!((ports[0].rx, ports[0].ry), (0, 0));
    let s_stick = poller.step_motion();
    assert!(s_stick[0][0] > 5.0);

    // 触发摇一摇脉冲
    poller.trigger_shake();
    let s_shake = poller.step_motion();
    assert!(s_shake[0][0].abs() > 10.0 || s_shake[0][1] > 10.0);
}

#[test]
fn per_port_rumble_tracks_four_ports_independently() {
    let mut poller = InputPoller::new_headless();
    poller.set_port_rumbles([(10_000, 1_000), (20_000, 2_000), (30_000, 3_000), (0, 500)]);
    assert_eq!(poller.rumble_state(), (10_000, 1_000));
    assert_eq!(
        poller.port_rumble_states(),
        [(10_000, 1_000), (20_000, 2_000), (30_000, 3_000), (0, 500)]
    );
    poller.set_rumble_enabled(false);
    assert_eq!(poller.port_rumble_states(), [(0, 0); MAX_CONTROLLER_PORTS]);
}

#[test]
fn keyboard_aliases_release_independently_and_clear_unmapped_keys() {
    let mut input = InputPoller::new_headless();
    input.set_keyboard_key_for("nes", "up", true);
    input.set_keyboard_key_for("nes", "W", true);
    assert_eq!(input.poll_for("nes"), 1 << 4);
    input.set_keyboard_key_for("nes", "up", false);
    assert_eq!(input.poll_for("nes"), 1 << 4);
    input.set_keyboard_key_for("nes", "w", false);
    assert_eq!(input.poll_for("nes"), 0);
    input.set_keyboard_key_for("nes", "p", true);
    assert_eq!(input.held_keys().collect::<Vec<_>>(), ["p"]);
    input.clear_desktop();
    assert_eq!(input.held_keys().count(), 0);
}

#[test]
fn quick_pad_tap_survives_both_sampling_stages_without_leaking_pause_chord() {
    let mut input = InputPoller::new_headless();
    let mut buffer = crate::sim_thread::PortBuffer::default();
    let slot = &mut input.pad_slots[0];
    assert!(!slot.press(Button::Select, true, true));
    assert!(slot.press(Button::Start, true, true));
    let slot = &mut input.pad_slots[2];
    slot.press(Button::South, true, false);
    slot.raw_buttons = 0;
    slot.lx = 1.0;
    buffer.update(input.poll_ports("wiiu"));
    input.pad_slots[2].lx = 0.0;
    buffer.update(input.poll_ports("wiiu"));
    let frame = buffer.sample();
    assert_eq!(frame[0].buttons, 0);
    assert_eq!(frame[2].buttons, 1);
    assert_eq!(frame[2].lx, 0);
    assert_eq!(buffer.sample()[2].buttons, 0);
    input.pad_slots[1].press(Button::East, true, false);
    buffer.update(input.poll_ports("wiiu"));
    assert_eq!(buffer.sample()[1].buttons, 1 << 8);
    buffer.update(input.poll_ports("wiiu"));
    input.clear_desktop();
    buffer.update(input.poll_ports("wiiu"));
    assert_eq!(buffer.sample()[1].buttons, 0);
}

#[test]
fn left_stick_synthesizes_dpad_only_on_non_analog_platforms() {
    let mut poller = InputPoller::new_headless();
    poller.pad_slots[0].lx = 0.9;
    poller.pad_slots[0].ly = 0.9; // gilrs up = +1.0
    // NES / Arcade (no analog sticks): Left Stick drives D-Pad Up + Right
    let nes = poller.poll_ports("nes")[0];
    assert_eq!(
        nes.buttons,
        (1 << crate::keymap::BIT_UP) | (1 << crate::keymap::BIT_RIGHT)
    );
    let arcade = poller.poll_ports("arcade")[0];
    assert_eq!(
        arcade.buttons,
        (1 << crate::keymap::BIT_UP) | (1 << crate::keymap::BIT_RIGHT)
    );
    // Wii U / PS2 (analog sticks): Left Stick stays purely analog, zero D-Pad leak
    let wiiu = poller.poll_ports("wiiu")[0];
    assert_eq!(wiiu.buttons, 0);
    assert!(wiiu.lx > 20_000 && wiiu.ly < -20_000);
}

#[test]
fn flash_defaults_to_direct_keyboard_and_synthesizes_gamepad_keys() {
    let mut poller = InputPoller::new_headless();
    poller.set_active_platform("flash");
    assert!(poller.keyboard_passthrough());

    // Direct keyboard passthrough: Shift & uppercase pass through verbatim without retro joypad bits
    assert_eq!(poller.set_keyboard_key_for("flash", "shift", true), "shift");
    assert_eq!(poller.set_keyboard_key_for("flash", "A", true), "A");
    assert_eq!(poller.poll_ports("flash")[0].buttons, 0);
    assert_eq!(poller.set_keyboard_key_for("flash", "A", false), "A");
    assert_eq!(poller.set_keyboard_key_for("flash", "shift", false), "shift");

    // Gamepad on Flash: Left Stick Up + South -> emits ("up", "space") key events
    poller.pad_slots[0].ly = 0.9;
    poller.pad_slots[0].raw_buttons = button_bit(Button::South);
    let _ = poller.poll_ports("flash");
    let pressed = poller.sync_flash_pad_keys();
    assert!(pressed.contains(&(true, "up".to_owned())));
    assert!(pressed.contains(&(true, "space".to_owned())));

    // Releasing gamepad emits matching key-up events
    poller.pad_slots[0].ly = 0.0;
    poller.pad_slots[0].raw_buttons = 0;
    let _ = poller.poll_ports("flash");
    let released = poller.sync_flash_pad_keys();
    assert!(released.contains(&(false, "up".to_owned())));
    assert!(released.contains(&(false, "space".to_owned())));

    // Turning off direct keyboard translates custom Flash remaps to canonical Flash keys
    poller.set_keyboard_passthrough(false);
    poller.set_scoped_bindings(
        BTreeMap::from([("flash".into(), BTreeMap::from([("up".into(), "w".into())]))]),
        BTreeMap::new(),
    );
    assert_eq!(poller.set_keyboard_key_for("flash", "w", true), "up");
    assert_eq!(poller.set_keyboard_key_for("flash", "w", false), "up");
}

#[test]
fn menu_repeat_uses_hysteresis_and_tracks_each_source() {
    use gilrs::Axis::LeftStickX;
    let mut nav = NavRepeat::default();
    let t = Instant::now();
    let right = NavSource::Button(Button::DPadRight);
    assert_eq!(nav.stick(1, LeftStickX, 0.36, 0.35, t), Some("right"));
    assert_eq!(nav.stick(1, LeftStickX, 0.31, 0.35, t), None);
    assert_eq!(nav.stick(1, LeftStickX, 0.36, 0.35, t), None);
    assert_eq!(nav.update(1, right, Some("right"), t), None);
    nav.stick(1, LeftStickX, 0.0, 0.35, t);
    nav.update(2, right, None, t);
    assert_eq!(nav.due(t + Duration::from_millis(319)), None);
    assert_eq!(nav.due(t + Duration::from_millis(320)), Some("right"));
    assert_eq!(nav.due(t + Duration::from_millis(439)), None);
    assert_eq!(nav.due(t + Duration::from_millis(440)), Some("right"));
    nav.update(1, right, None, t);
    assert_eq!(nav.due(t + Duration::from_secs(1)), None);
}

#[test]
fn wiiu_custom_sticks_follow_keyboard_port_and_preserve_physical_axes() {
    let mut poller = InputPoller::new_headless();
    poller.set_keyboard_port(Some(1));
    poller.pad_slots[1].lx = -1.0;
    poller.pad_slots[1].ry = 1.0;
    let custom = BTreeMap::from([
        ("rs_right".into(), "p".into()),
        ("ls_up".into(), "v".into()),
    ]);
    poller.set_scoped_bindings(BTreeMap::from([("wiiu".into(), custom)]), BTreeMap::new());
    for key in ["w", "right"] {
        poller.set_keyboard_key_for("wiiu", key, true);
    }
    let p = poller.poll_ports("wiiu")[1];
    assert_eq!((p.ly, p.rx, p.buttons), (0, 0, 0));
    for key in ["v", "p"] {
        poller.set_keyboard_key_for("wiiu", key, true);
    }
    let ports = poller.poll_ports("wiiu");
    assert_eq!(ports[0], crate::libretro::ControllerInput::default());
    let p = ports[1];
    assert_eq!((p.lx, p.ly, p.rx, p.ry), (-32767, -32767, 32767, -32767));
    poller.set_keyboard_port(None);
    let p = poller.poll_ports("wiiu")[1];
    assert_eq!((p.ly, p.rx), (0, 0));
    poller.clear_desktop();
    poller.set_keyboard_port(Some(0));
    poller.set_keyboard_key_for("nes", "w", true);
    assert_eq!(poller.poll_for("nes"), 1 << 4);
}
