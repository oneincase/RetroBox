//! Libretro P1–P4 多手柄路由、分核心物理按键重映射、可调摇杆死区与 6 轴体感输入。
use retrobox_emulator::keymap::{core_profile, CANONICAL_PAD_CODES};
use std::{collections::BTreeMap, fs, io, path::Path};

pub const INPUT_MAPS_FILE: &str = "input-maps-v1.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct InputMaps {
    pub pads: BTreeMap<String, BTreeMap<String, String>>,
}

pub fn load_input_maps(root: &Path) -> InputMaps {
    let path = root.join(INPUT_MAPS_FILE);
    let Ok(bytes) = fs::read(path) else {
        return InputMaps::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_input_maps(root: &Path, maps: &InputMaps) -> io::Result<()> {
    let tmp = root.join(format!("{INPUT_MAPS_FILE}.tmp"));
    let json = serde_json::to_vec_pretty(maps).map_err(io::Error::other)?;
    fs::write(&tmp, json)?;
    fs::rename(tmp, root.join(INPUT_MAPS_FILE))
}

pub fn android_raw_bit_to_code(raw: u32) -> Option<&'static str> {
    match raw {
        16 => Some("dpad_up"),
        32 => Some("dpad_down"),
        64 => Some("dpad_left"),
        128 => Some("dpad_right"),
        256 => Some("south"),
        1 => Some("east"),
        512 => Some("west"),
        1024 => Some("north"),
        2048 => Some("l1"),
        4096 => Some("r1"),
        16384 => Some("l2"),
        32768 => Some("r2"),
        4 => Some("select"),
        8 => Some("start"),
        65536 => Some("l3"),
        131072 => Some("r3"),
        8192 => Some("mode"),
        _ => None,
    }
}

pub fn code_to_android_raw_bit(code: &str) -> u32 {
    match code {
        "dpad_up" => 16,
        "dpad_down" => 32,
        "dpad_left" => 64,
        "dpad_right" => 128,
        "south" => 256,
        "east" => 1,
        "west" => 512,
        "north" => 1024,
        "l1" => 2048,
        "r1" => 4096,
        "l2" => 16384,
        "r2" => 32768,
        "select" => 4,
        "start" => 8,
        "l3" => 65536,
        "r3" => 131072,
        "mode" => 8192,
        _ => 0,
    }
}

pub fn pad_code_label(code: &str, style: &str, english: bool) -> &'static str {
    match (code, style) {
        ("dpad_up", _) => if english { "D-Up" } else { "十字键 上" },
        ("dpad_down", _) => if english { "D-Down" } else { "十字键 下" },
        ("dpad_left", _) => if english { "D-Left" } else { "十字键 左" },
        ("dpad_right", _) => if english { "D-Right" } else { "十字键 右" },
        ("south", "ps") => "×",
        ("east", "ps") => "○",
        ("west", "ps") => "□",
        ("north", "ps") => "△",
        ("south", "switch") => "B",
        ("east", "switch") => "A",
        ("west", "switch") => "Y",
        ("north", "switch") => "X",
        ("south", _) => "A",
        ("east", _) => "B",
        ("west", _) => "X",
        ("north", _) => "Y",
        ("l1", "ps") => "L1",
        ("r1", "ps") => "R1",
        ("l2", "ps") => "L2",
        ("r2", "ps") => "R2",
        ("l1", "switch") => "L",
        ("r1", "switch") => "R",
        ("l2", "switch") => "ZL",
        ("r2", "switch") => "ZR",
        ("l1", _) => "LB",
        ("r1", _) => "RB",
        ("l2", _) => "LT",
        ("r2", _) => "RT",
        ("l3", _) => "L3",
        ("r3", _) => "R3",
        ("start", _) => "Start",
        ("select", _) => "Select",
        ("mode", _) => "Guide",
        _ => "?",
    }
}

/// Android `MainActivity.button(code)` 与既有单键默认映射一致：
/// `south` (BUTTON_A, bit 256) -> Libretro A，`east` (BUTTON_B, bit 1) -> Libretro B。
pub fn default_android_pad_for_action(action: &str) -> &'static str {
    match action {
        "up" => "dpad_up",
        "down" => "dpad_down",
        "left" => "dpad_left",
        "right" => "dpad_right",
        "a" => "south",
        "b" => "east",
        "x" => "west",
        "y" => "north",
        "l" => "l1",
        "r" => "r1",
        "l2" => "l2",
        "r2" => "r2",
        "l3" => "l3",
        "r3" => "r3",
        "start" => "start",
        "select" => "select",
        _ => "",
    }
}

pub fn default_gamepad_bit(raw: u32, layout: i32) -> u16 {
    match raw {
        1024 => 2,
        2048 => 1024,
        4096 if layout > 0 => 2048,
        16384 if matches!(layout, 4 | 5 | 6 | 7) => 4096,
        16384 => 1024,
        32768 if matches!(layout, 4 | 5 | 6 | 7) => 8192,
        32768 => 2048,
        65536 => 16384,  // L3 -> RetroPad L3 (1 << 14)
        131072 => 32768, // R3 -> RetroPad R3 (1 << 15)
        r if r <= u16::MAX as u32 => r as u16,
        _ => 0,
    }
}

impl InputMaps {
    pub fn effective_pad_code(&self, platform: &str, action: &str, ps_swap: bool) -> String {
        if let Some(custom) = self.pads.get(platform).and_then(|m| m.get(action)) {
            if !custom.is_empty() {
                return custom.clone();
            }
        }
        let effective_action = if ps_swap && matches!(platform, "ps1" | "psp") {
            match action {
                "a" => "b",
                "b" => "a",
                other => other,
            }
        } else {
            action
        };
        let def = default_android_pad_for_action(effective_action);
        if !def.is_empty() {
            def.to_owned()
        } else {
            core_profile(platform)
                .actions
                .iter()
                .find(|s| s.action == action)
                .map_or_else(String::new, |s| s.default_pad.to_owned())
        }
    }

    pub fn assign_and_swap(
        &mut self,
        platform: &str,
        action: &str,
        new_pad_code: &str,
    ) -> Option<(String, String)> {
        if !CANONICAL_PAD_CODES.contains(&new_pad_code) {
            return None;
        }
        let prev_code = self.effective_pad_code(platform, action, false);
        let profile = core_profile(platform);
        let mut conflict: Option<String> = None;
        for spec in profile.actions {
            if spec.bit.is_none() || spec.action == action {
                continue;
            }
            if self.effective_pad_code(platform, spec.action, false) == new_pad_code {
                conflict = Some(spec.action.to_owned());
                break;
            }
        }
        let map = self.pads.entry(platform.to_owned()).or_default();
        let swapped = if let Some(other) = conflict {
            if !prev_code.is_empty() {
                map.insert(other.clone(), prev_code.clone());
                Some((other, prev_code))
            } else {
                None
            }
        } else {
            None
        };
        map.insert(action.to_owned(), new_pad_code.to_owned());
        swapped
    }

    pub fn reset_platform(&mut self, platform: &str) {
        self.pads.remove(platform);
    }

    pub fn resolve_android_mask(
        &self,
        platform: &str,
        layout: i32,
        raw_bits: u32,
        ps_swap: bool,
    ) -> u16 {
        let has_override = self.pads.get(platform).is_some_and(|m| !m.is_empty());
        if !has_override && !(ps_swap && matches!(platform, "ps1" | "psp")) {
            let mut out = 0u16;
            for shift in 0..18u32 {
                let single = 1u32 << shift;
                if (raw_bits & single) != 0 {
                    out |= default_gamepad_bit(single, layout);
                }
            }
            return out;
        }
        let mut out = 0u16;
        for spec in core_profile(platform).actions {
            let Some(bit) = spec.bit else { continue };
            let code = self.effective_pad_code(platform, spec.action, ps_swap);
            let target_raw = code_to_android_raw_bit(&code);
            if target_raw != 0 && (raw_bits & target_raw) != 0 {
                out |= 1u16 << bit;
            }
        }
        // 保留未自定义时的肩键/方向兜底映射（L2/R2 默认映射）
        if (raw_bits & 16384) != 0 && !matches!(platform, "n64" | "ps1" | "arcade" | "saturn") {
            out |= 1024;
        }
        if (raw_bits & 32768) != 0 && !matches!(platform, "n64" | "ps1" | "arcade" | "saturn") {
            out |= if layout > 0 { 2048 } else { 0 };
        }
        out
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MotionCalibration {
    pub bias_ax: f32,
    pub bias_ay: f32,
    pub bias_az: f32,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn build_sensor_state(
    motion_enabled: bool,
    raw6: [f32; 6],
    stick_motion: bool,
    rx: i16,
    ry: i16,
    cal: MotionCalibration,
) -> [f32; 6] {
    let mut state = if motion_enabled {
        [
            raw6[0] - cal.bias_ax,
            raw6[1] - cal.bias_ay,
            raw6[2] - cal.bias_az,
            raw6[3],
            raw6[4],
            raw6[5],
        ]
    } else {
        [0.0, 9.81, 0.0, 0.0, 0.0, 0.0]
    };
    if stick_motion && (rx != 0 || ry != 0) {
        let sx = (f32::from(rx) / f32::from(i16::MAX)) * 6.5;
        let sy = (f32::from(ry) / f32::from(i16::MAX)) * 6.5;
        state[0] = (state[0] + sx).clamp(-19.6, 19.6);
        state[1] = (state[1] + sy).clamp(-19.6, 19.6);
        state[3] += -sy * 0.45;
        state[4] += sx * 0.45;
    }
    state
}

pub struct Controls {
    fingers: BTreeMap<i32, u16>,
    engine_bits: u16,
    engine_left: (i16, i16),
    engine_right: (i16, i16),
    devices: BTreeMap<i32, (u16, u16)>,
    raw_pad_keys: BTreeMap<i32, u32>,
    device_left_axes: BTreeMap<i32, (i16, i16)>,
    device_right_axes: BTreeMap<i32, (i16, i16)>,
    touch_left_axes: BTreeMap<i32, (i16, i16)>,
    touch_right_axes: BTreeMap<i32, (i16, i16)>,
    connected_order: Vec<i32>,
    port_overrides: BTreeMap<i32, usize>,
    deadzone: f32,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            fingers: BTreeMap::new(),
            engine_bits: 0,
            engine_left: (0, 0),
            engine_right: (0, 0),
            devices: BTreeMap::new(),
            raw_pad_keys: BTreeMap::new(),
            device_left_axes: BTreeMap::new(),
            device_right_axes: BTreeMap::new(),
            touch_left_axes: BTreeMap::new(),
            touch_right_axes: BTreeMap::new(),
            connected_order: Vec::new(),
            port_overrides: BTreeMap::new(),
            deadzone: 0.12,
        }
    }
}

fn axis_i16_dz(v: f32, deadzone: f32) -> i16 {
    if !v.is_finite() || v.abs() < deadzone {
        0
    } else {
        (v.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
    }
}

impl Controls {
    pub fn set_deadzone_pct(&mut self, pct: u8) {
        self.deadzone = (pct.clamp(10, 50) as f32) / 100.0;
    }

    fn note_device(&mut self, device: i32) {
        if !self.connected_order.contains(&device) {
            self.connected_order.push(device);
        }
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn set_device_port(&mut self, device: i32, port: Option<usize>) {
        self.note_device(device);
        match port {
            Some(p) => {
                self.port_overrides.insert(device, p.min(3));
            }
            None => {
                self.port_overrides.remove(&device);
            }
        }
    }

    pub fn assigned_port(&self, device: i32) -> usize {
        if let Some(&p) = self.port_overrides.get(&device) {
            return p.min(3);
        }
        let mut auto_rank = 0usize;
        for &d in &self.connected_order {
            if d == device {
                return auto_rank.min(3);
            }
            if !self.port_overrides.contains_key(&d) {
                auto_rank += 1;
            }
        }
        0
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn sync_connected_ids(&mut self, live_ids: &[i32]) {
        for &id in live_ids {
            self.note_device(id);
        }
        self.connected_order.retain(|id| {
            live_ids.contains(id)
                || self.devices.contains_key(id)
                || self.raw_pad_keys.contains_key(id)
        });
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn device_for_port(&self, port: usize) -> i32 {
        for &d in &self.connected_order {
            if self.assigned_port(d) == port {
                return d;
            }
        }
        -1
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn touch(&mut self, id: i32, buttons: Option<u16>) {
        if let Some(mask) = buttons {
            self.fingers.insert(id, mask);
        } else {
            self.fingers.remove(&id);
        }
        self.touch_left_axes.remove(&id);
        self.touch_right_axes.remove(&id);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn touch_left_analog(&mut self, id: i32, axes: Option<(i16, i16)>) {
        self.fingers.remove(&id);
        self.touch_right_axes.remove(&id);
        if let Some(xy) = axes {
            self.touch_left_axes.insert(id, xy);
        } else {
            self.touch_left_axes.remove(&id);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn touch_right_analog(&mut self, id: i32, axes: Option<(i16, i16)>) {
        self.fingers.remove(&id);
        self.touch_left_axes.remove(&id);
        if let Some(xy) = axes {
            self.touch_right_axes.insert(id, xy);
        } else {
            self.touch_right_axes.remove(&id);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has(&self, id: i32) -> bool {
        self.fingers.contains_key(&id)
            || self.touch_left_axes.contains_key(&id)
            || self.touch_right_axes.contains_key(&id)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn owns_left_stick(&self, id: i32) -> bool {
        self.touch_left_axes.contains_key(&id)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn owns_right_stick(&self, id: i32) -> bool {
        self.touch_right_axes.contains_key(&id)
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn set_touch_snapshot(&mut self, bits: u16, lx: i16, ly: i16, rx: i16, ry: i16) {
        self.engine_bits = bits;
        self.engine_left = (lx, ly);
        self.engine_right = (rx, ry);
    }

    pub fn cancel(&mut self) {
        self.fingers.clear();
        self.engine_bits = 0;
        self.engine_left = (0, 0);
        self.engine_right = (0, 0);
        self.touch_left_axes.clear();
        self.touch_right_axes.clear();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn key(&mut self, device: i32, bit: u16, down: bool) {
        self.note_device(device);
        let keys = &mut self.devices.entry(device).or_default().0;
        if down {
            *keys |= bit
        } else {
            *keys &= !bit
        }
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn raw_pad_key(&mut self, device: i32, raw_bit: u32, down: bool) {
        self.note_device(device);
        let keys = self.raw_pad_keys.entry(device).or_default();
        if down {
            *keys |= raw_bit;
        } else {
            *keys &= !raw_bit;
        }
    }

    pub fn stick(&mut self, device: i32, x: f32, y: f32) {
        self.note_device(device);
        let dz = self.deadzone.max(0.10);
        let axes = &mut self.devices.entry(device).or_default().1;
        let axis = |v: f32, negative: u16, positive: u16| {
            let bit = if v < 0.0 { negative } else { positive };
            let threshold = if *axes & bit == 0 {
                dz.max(0.5)
            } else {
                (dz.max(0.5) * 0.7).max(0.25)
            };
            if v.abs() >= threshold {
                bit
            } else {
                0
            }
        };
        *axes = axis(x, 64, 128) | axis(y, 16, 32);
        self.device_left_axes
            .insert(device, (axis_i16_dz(x, dz), axis_i16_dz(y, dz)));
    }

    pub fn right_stick(&mut self, device: i32, x: f32, y: f32) {
        self.note_device(device);
        let dz = self.deadzone.max(0.10);
        self.device_right_axes
            .insert(device, (axis_i16_dz(x, dz), axis_i16_dz(y, dz)));
    }

    pub fn unplug(&mut self, device: i32) {
        self.devices.remove(&device);
        self.raw_pad_keys.remove(&device);
        self.device_left_axes.remove(&device);
        self.device_right_axes.remove(&device);
        self.connected_order.retain(|&d| d != device);
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn clear_live_inputs(&mut self) {
        self.fingers.clear();
        self.engine_bits = 0;
        self.engine_left = (0, 0);
        self.engine_right = (0, 0);
        self.devices.clear();
        self.raw_pad_keys.clear();
        self.device_left_axes.clear();
        self.device_right_axes.clear();
        self.touch_left_axes.clear();
        self.touch_right_axes.clear();
    }

    pub fn mask(&self) -> u16 {
        let touch = self.fingers.values().fold(self.engine_bits, |m, b| m | b);
        self.devices.values().fold(touch, |m, (k, a)| m | k | a)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn state(&self) -> (u16, i16, i16, i16, i16) {
        let combine = |a: Option<&(i16, i16)>, b: Option<&(i16, i16)>| {
            a.copied()
                .filter(|&(x, y)| x != 0 || y != 0)
                .or_else(|| b.copied())
                .unwrap_or((0, 0))
        };
        let t_left = self.touch_left_axes.values().copied().next();
        let d_left = self
            .device_left_axes
            .values()
            .copied()
            .find(|&(x, y)| x != 0 || y != 0);
        let (lx, ly) = combine(t_left.as_ref(), d_left.as_ref());

        let t_right = self.touch_right_axes.values().copied().next();
        let d_right = self
            .device_right_axes
            .values()
            .copied()
            .find(|&(x, y)| x != 0 || y != 0);
        let (rx, ry) = combine(t_right.as_ref(), d_right.as_ref());

        (self.mask(), lx, ly, rx, ry)
    }

    /// 导出 P1–P4 全四口控制状态；P1 融合触屏虚拟按键与 P1 实体手柄，P2–P4 对应各自接入的实体手柄。
    pub fn all_ports_state(
        &self,
        platform: &str,
        layout: i32,
        maps: &InputMaps,
        ps_swap: bool,
    ) -> [(u16, i16, i16, i16, i16); 4] {
        let mut out = [(0u16, 0i16, 0i16, 0i16, 0i16); 4];
        out[0].0 = self.fingers.values().fold(self.engine_bits, |m, b| m | b);
        if self.engine_left != (0, 0) {
            out[0].1 = self.engine_left.0;
            out[0].2 = self.engine_left.1;
        } else if let Some((lx, ly)) = self
            .touch_left_axes
            .values()
            .copied()
            .find(|&(x, y)| x != 0 || y != 0)
        {
            out[0].1 = lx;
            out[0].2 = ly;
        }
        if self.engine_right != (0, 0) {
            out[0].3 = self.engine_right.0;
            out[0].4 = self.engine_right.1;
        } else if let Some((rx, ry)) = self
            .touch_right_axes
            .values()
            .copied()
            .find(|&(x, y)| x != 0 || y != 0)
        {
            out[0].3 = rx;
            out[0].4 = ry;
        }
        for &dev in &self.connected_order {
            let port = self.assigned_port(dev);
            if port >= 4 {
                continue;
            }
            if let Some(&raw) = self.raw_pad_keys.get(&dev) {
                out[port].0 |= maps.resolve_android_mask(platform, layout, raw, ps_swap);
            } else if let Some(&(k, _)) = self.devices.get(&dev) {
                out[port].0 |= k;
            }
            if let Some(&(_, a)) = self.devices.get(&dev) {
                out[port].0 |= a;
            }
            if let Some(&(lx, ly)) = self.device_left_axes.get(&dev) {
                if (out[port].1 == 0 && out[port].2 == 0) && (lx != 0 || ly != 0) {
                    out[port].1 = lx;
                    out[port].2 = ly;
                }
            }
            if let Some(&(rx, ry)) = self.device_right_axes.get(&dev) {
                if (out[port].3 == 0 && out[port].4 == 0) && (rx != 0 || ry != 0) {
                    out[port].3 = rx;
                    out[port].4 = ry;
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum HitResult {
    Buttons(u16),
    LeftStick(i16, i16),
    RightStick(i16, i16),
    ToggleLeftMode,
}

#[cfg_attr(not(test), allow(dead_code))]
fn radial_stick_axes(x: f32, y: f32, cx: f32, cy: f32, max_r: f32, dz_r: f32) -> (i16, i16) {
    let dx = x - cx;
    let dy = y - cy;
    let dist = dx.hypot(dy);
    if dist < dz_r {
        return (0, 0);
    }
    let scale = (dist / max_r.max(1.0)).min(1.0) / dist;
    let nx = dx * scale;
    let ny = dy * scale;
    (
        (nx.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16,
        (ny.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn left_stick_axes(x: f32, y: f32, unit: f32, extra: f32) -> (i16, i16) {
    radial_stick_axes(x, y, 1.5 * unit, extra + 1.5 * unit, 1.15 * unit, 0.08 * unit)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn left_stick_axes_for(layout: i32, x: f32, y: f32, unit: f32, extra: f32) -> (i16, i16) {
    if layout == 7 {
        radial_stick_axes(x, y, 0.86 * unit, extra + 0.78 * unit, 0.68 * unit, 0.08 * unit)
    } else {
        left_stick_axes(x, y, unit, extra)
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn n64_c_pad_axes(x: f32, y: f32, width: f32, unit: f32, extra: f32) -> (i16, i16) {
    let cx = width - 1.55 * unit;
    let cy = extra + 0.80 * unit;
    let dx = x - cx;
    let dy = y - cy;
    if dx.hypot(dy) < 0.14 * unit {
        return (0, 0);
    }
    if dx.abs() >= dy.abs() {
        (if dx < 0.0 { -i16::MAX } else { i16::MAX }, 0)
    } else {
        (0, if dy < 0.0 { -i16::MAX } else { i16::MAX })
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn right_stick_axes_for(
    layout: i32,
    x: f32,
    y: f32,
    width: f32,
    unit: f32,
    extra: f32,
) -> (i16, i16) {
    if layout == 7 {
        radial_stick_axes(
            x,
            y,
            width - 2.00 * unit,
            extra + 2.02 * unit,
            0.68 * unit,
            0.08 * unit,
        )
    } else {
        n64_c_pad_axes(x, y, width, unit, extra)
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn hit_switch_pro(x: f32, y: f32, width: f32, unit: f32, bottom: f32) -> HitResult {
    let extra = 42.0;
    if (0.0..=36.0).contains(&y) {
        if (0.0..=1.25 * unit).contains(&x) {
            return HitResult::Buttons(1024); // L
        }
        if (1.35 * unit..=2.60 * unit).contains(&x) {
            return HitResult::Buttons(4096); // ZL
        }
        if (width - 2.60 * unit..=width - 1.35 * unit).contains(&x) {
            return HitResult::Buttons(8192); // ZR
        }
        if (width - 1.25 * unit..=width).contains(&x) {
            return HitResult::Buttons(2048); // R
        }
        return HitResult::Buttons(0);
    }
    if (bottom - 42.0..=bottom).contains(&y) {
        let mid = x - width / 2.0;
        if (-142.0..=-86.0).contains(&mid) {
            return HitResult::Buttons(16384); // L3
        }
        if (-82.0..=-6.0).contains(&mid) {
            return HitResult::Buttons(4); // − (SELECT)
        }
        if (6.0..=82.0).contains(&mid) {
            return HitResult::Buttons(8); // + (START)
        }
        if (86.0..=142.0).contains(&mid) {
            return HitResult::Buttons(32768); // R3
        }
    }
    if (x - 0.86 * unit).hypot(y - (extra + 0.78 * unit)) <= 0.84 * unit {
        let (lx, ly) = left_stick_axes_for(7, x, y, unit, extra);
        return HitResult::LeftStick(lx, ly);
    }
    let dx = x - 2.02 * unit;
    let dy = y - (extra + 1.98 * unit);
    if dx.abs() <= 0.92 * unit && dy.abs() <= 0.92 * unit {
        let h = if dx < -0.20 * unit {
            64
        } else if dx > 0.20 * unit {
            128
        } else {
            0
        };
        let v = if dy < -0.20 * unit {
            16
        } else if dy > 0.20 * unit {
            32
        } else {
            0
        };
        return HitResult::Buttons(h | v);
    }
    if (x - (width - 2.00 * unit)).hypot(y - (extra + 2.02 * unit)) <= 0.84 * unit {
        let (rx, ry) = right_stick_axes_for(7, x, y, width, unit, extra);
        return HitResult::RightStick(rx, ry);
    }
    // Nintendo X(512) / Y(2) / A(256) / B(1) diamond at upper-right
    let fx = width - 1.00 * unit;
    let fy = extra + 0.90 * unit;
    let mut best: Option<(f32, u16)> = None;
    for (bx, by, bit) in [
        (fx, fy - 0.54 * unit, 512u16), // X (top)
        (fx - 0.54 * unit, fy, 2u16),   // Y (left)
        (fx + 0.54 * unit, fy, 256u16), // A (right)
        (fx, fy + 0.54 * unit, 1u16),   // B (bottom)
    ] {
        let d = (x - bx).hypot(y - by);
        if d <= 0.48 * unit && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, bit));
        }
    }
    HitResult::Buttons(best.map_or(0, |(_, bit)| bit))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn hit_layout_rich(
    x: f32,
    y: f32,
    width: f32,
    unit: f32,
    bottom: f32,
    layout: i32,
    left_analog_mode: bool,
) -> HitResult {
    if layout == 7 {
        return hit_switch_pro(x, y, width, unit, bottom);
    }
    if layout <= 2 {
        return HitResult::Buttons(hit_layout(x, y, width, unit, bottom, layout));
    }
    let extra = 42.0;
    if (0.0..=36.0).contains(&y) {
        if layout == 5 || layout == 6 {
            if (0.0..=1.02 * unit).contains(&x) {
                return HitResult::Buttons(1024); // L1 / L
            }
            if (1.10 * unit..=2.08 * unit).contains(&x) {
                return HitResult::Buttons(4096); // L2 / ZL / Z
            }
            if (2.16 * unit..=3.34 * unit).contains(&x) {
                return HitResult::ToggleLeftMode;
            }
            if (width - 2.08 * unit..=width - 1.10 * unit).contains(&x) {
                return HitResult::Buttons(8192); // R2 / ZR
            }
            if (width - 1.02 * unit..=width).contains(&x) {
                return HitResult::Buttons(2048); // R1 / R
            }
        } else if layout == 4 {
            if (0.0..=1.5 * unit).contains(&x) {
                return HitResult::Buttons(1024); // L
            }
            if (1.65 * unit..=3.05 * unit).contains(&x) {
                return HitResult::Buttons(4096); // Z (Libretro L2)
            }
            if (width - 3.3 * unit..=width - 1.75 * unit).contains(&x) {
                return HitResult::ToggleLeftMode;
            }
            if (width - 1.5 * unit..=width).contains(&x) {
                return HitResult::Buttons(2048); // R
            }
        } else {
            if (0.0..=2.0 * unit).contains(&x) {
                return HitResult::Buttons(1024); // L
            }
            if (2.15 * unit..=3.65 * unit).contains(&x) {
                return HitResult::ToggleLeftMode;
            }
            if (width - 2.0 * unit..=width).contains(&x) {
                return HitResult::Buttons(2048); // R
            }
        }
        return HitResult::Buttons(0);
    }

    let dy_pad = y - extra;
    let dx = (x - 1.5 * unit) / unit;
    let dy = (dy_pad - 1.5 * unit) / unit;
    if dx.abs() <= 1.5 && dy.abs() <= 1.5 {
        if left_analog_mode {
            let (lx, ly) = left_stick_axes(x, y, unit, extra);
            return HitResult::LeftStick(lx, ly);
        }
        let h = if dx < -0.42 {
            64
        } else if dx > 0.42 {
            128
        } else {
            0
        };
        let v = if dy < -0.42 {
            16
        } else if dy > 0.42 {
            32
        } else {
            0
        };
        return HitResult::Buttons(h | v);
    }

    if layout == 4 {
        // N64 right C-pad diamond + B (1<<1) + A (1<<0) + centered Start (1<<3).
        let c_cx = width - 1.55 * unit;
        let c_cy = extra + 0.80 * unit;
        if (x - c_cx).hypot(y - c_cy) <= 0.78 * unit {
            let (rx, ry) = n64_c_pad_axes(x, y, width, unit, extra);
            return HitResult::RightStick(rx, ry);
        }
        for (bx, by, bit) in [
            (width - 2.25 * unit, extra + 2.28 * unit, 2u16), // B (Y in libretro standard_map)
            (width - 0.85 * unit, extra + 2.12 * unit, 1u16), // A (B in libretro standard_map)
        ] {
            if (x - bx).hypot(y - by) <= 0.58 * unit {
                return HitResult::Buttons(bit);
            }
        }
        if (bottom - 44.0..=bottom).contains(&y) && (x - width / 2.0).abs() <= 48.0 {
            return HitResult::Buttons(8); // START
        }
        return HitResult::Buttons(0);
    }

    // Layout 3 (PSP): same 4-button face diamond + Select/Start as Layout 2.
    HitResult::Buttons(hit_layout(x, y, width, unit, bottom, 2))
}

// All positions are in Slint logical pixels, relative to the pad surface.
// layout: 0 = Classic (D-pad, B/A, Select/Start)
//         1 = Shoulders (L/R strip above D-pad & B/A)
//         2 = Extended (L/R strip + 4 face diamond X/Y/B/A)
#[cfg_attr(not(test), allow(dead_code))]
pub fn hit_layout(x: f32, y: f32, width: f32, unit: f32, bottom: f32, layout: i32) -> u16 {
    let extra = if layout > 0 { 42.0 } else { 0.0 };
    if layout > 0 && (0.0..=36.0).contains(&y) {
        if (0.0..=2.0 * unit).contains(&x) {
            return 1024; // Libretro L (1 << 10)
        }
        if (width - 2.0 * unit..=width).contains(&x) {
            return 2048; // Libretro R (1 << 11)
        }
    }
    let dy_pad = y - extra;
    let dx = (x - 1.5 * unit) / unit;
    let dy = (dy_pad - 1.5 * unit) / unit;
    if dx.abs() <= 1.5 && dy.abs() <= 1.5 {
        let h = if dx < -0.42 {
            64
        } else if dx > 0.42 {
            128
        } else {
            0
        };
        let v = if dy < -0.42 {
            16
        } else if dy > 0.42 {
            32
        } else {
            0
        };
        return h | v;
    }
    if layout == 2 {
        let cx = width - 1.35 * unit;
        let cy = extra + 1.5 * unit;
        let r = 0.75 * unit;
        let radius = 0.52 * unit;
        for (bx, by, bit) in [
            (cx, cy + r, 1),       // South B (1 << 0)
            (cx + r, cy, 256),     // East A  (1 << 8)
            (cx - r, cy, 2),       // West Y  (1 << 1)
            (cx, cy - r, 512),     // North X (1 << 9)
        ] {
            if (x - bx).hypot(y - by) <= radius {
                return bit;
            }
        }
    } else {
        for (cx, cy, bit) in [
            (width - unit * 0.65, extra + unit * 1.1, 256),
            (width - unit * 2.05, extra + unit * 1.9, 1),
        ] {
            if (x - cx).hypot(y - cy) <= unit * 0.65 {
                return bit;
            }
        }
    }
    if (bottom - 44.0..=bottom).contains(&y) {
        let offset = x - width / 2.0;
        if (6.0..=84.0).contains(&offset.abs()) {
            return if offset < 0.0 { 4 } else { 8 };
        }
    }
    0
}

#[allow(dead_code)]
pub fn hit(x: f32, y: f32, width: f32, unit: f32, bottom: f32) -> u16 {
    hit_layout(x, y, width, unit, bottom, 0)
}

/// Returns whether touch-screen / stylus input should be forwarded for the current screen layout.
/// Top-only (NDS/3DS) and TV-only (Wii U) modes suppress accidental touch presses.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn stylus_allowed_for_layout(platform: &str, preset_index: usize, cemu_layout: &str) -> bool {
    match platform {
        "nds" => preset_index != 1,
        "3ds" => preset_index != 2,
        "wiiu" => {
            let v = cemu_layout.trim().to_ascii_lowercase();
            !((v.starts_with("tv") || v == "default screen")
                && !v.contains("both")
                && !v.contains("gamepad")
                && !v.contains("separated"))
        }
        _ => true,
    }
}

/// Maps touch position inside the contain-fitted game viewport to Libretro pointer coordinates (-32767..=32767).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn map_viewport_pointer(
    px: f32,
    py: f32,
    vx: f32,
    vy: f32,
    vw: f32,
    vh: f32,
    fw: f32,
    fh: f32,
    require_inside: bool,
) -> Option<(i16, i16)> {
    if vw <= 0.0 || vh <= 0.0 || fw <= 0.0 || fh <= 0.0 {
        return None;
    }
    let aspect = fw / fh;
    let (iw, ih, ix, iy) = if vw / vh > aspect {
        let ih = vh;
        let iw = vh * aspect;
        (iw, ih, vx + (vw - iw) * 0.5, vy)
    } else {
        let iw = vw;
        let ih = vw / aspect;
        (iw, ih, vx, vy + (vh - ih) * 0.5)
    };
    if require_inside && (px < ix || px > ix + iw || py < iy || py > iy + ih) {
        return None;
    }
    let nx = ((px - ix) / iw).clamp(0.0, 1.0);
    let ny = ((py - iy) / ih).clamp(0.0, 1.0);
    let to_i16 = |n: f32| ((n * 2.0 - 1.0) * f32::from(i16::MAX)).round() as i16;
    Some((to_i16(nx), to_i16(ny)))
}

// Coalesce multi-port input between session ticks while preserving taps shorter than a tick.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct PortInput {
    pub held: u16,
    pub pressed: u16,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

#[derive(Default)]
pub struct Snapshot {
    ports: [PortInput; 4],
    pointer: Option<(i16, i16)>,
    reset: bool,
}

impl Snapshot {
    #[allow(dead_code)]
    pub fn update(&mut self, held: u16, reset: bool) {
        self.update_full(held, 0, 0, 0, 0, reset);
    }

    pub fn update_full(&mut self, held: u16, lx: i16, ly: i16, rx: i16, ry: i16, reset: bool) {
        self.update_ports([(held, lx, ly, rx, ry), Default::default(), Default::default(), Default::default()], reset);
    }

    pub fn update_ports(&mut self, next: [(u16, i16, i16, i16, i16); 4], reset: bool) {
        if reset {
            self.reset = true;
            for p in &mut self.ports {
                p.pressed = 0;
            }
            self.pointer = None;
        }
        for (slot, &(held, lx, ly, rx, ry)) in self.ports.iter_mut().zip(next.iter()) {
            slot.pressed |= held & !slot.held;
            slot.held = held;
            slot.lx = lx;
            slot.ly = ly;
            slot.rx = rx;
            slot.ry = ry;
        }
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn set_pointer(&mut self, point: Option<(i16, i16)>) {
        self.pointer = point;
    }

    #[allow(dead_code)]
    pub fn take(&mut self) -> (bool, u16, u16) {
        let p = &mut self.ports[0];
        (
            std::mem::take(&mut self.reset),
            std::mem::take(&mut p.pressed),
            p.held,
        )
    }

    #[allow(dead_code)]
    pub fn take_full(&mut self) -> (bool, u16, u16, i16, i16, i16, i16) {
        let (r, p, h, lx, ly, rx, ry, _) = self.take_with_pointer();
        (r, p, h, lx, ly, rx, ry)
    }

    #[allow(dead_code)]
    pub fn take_with_pointer(&mut self) -> (bool, u16, u16, i16, i16, i16, i16, Option<(i16, i16)>) {
        let (reset, ports, pointer) = self.take_ports_with_pointer();
        let p0 = ports[0];
        (reset, p0.pressed, p0.held, p0.lx, p0.ly, p0.rx, p0.ry, pointer)
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn take_ports_with_pointer(&mut self) -> (bool, [PortInput; 4], Option<(i16, i16)>) {
        let mut out = self.ports;
        for (dst, src) in out.iter_mut().zip(self.ports.iter_mut()) {
            dst.pressed = src.pressed;
            src.pressed = 0;
        }
        (std::mem::take(&mut self.reset), out, self.pointer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagonal_and_two_actions_slide_release_and_cancel() {
        let mut c = Controls::default();
        let pad = |x, y| Some(hit(x, y, 600., 50., 210.));
        c.touch(7, pad(135., 10.));
        c.touch(1, pad(567., 55.));
        c.touch(19, pad(498., 95.));
        assert_eq!(c.mask(), 128 | 16 | 256 | 1);
        c.touch(7, pad(300., 40.));
        c.touch(19, None);
        assert!(!c.has(19));
        assert_eq!(c.mask(), 256);
        c.touch(7, pad(566., 55.));
        c.touch(1, None);
        assert_eq!(c.mask(), 256);
        c.cancel();
        assert_eq!(c.mask(), 0);
        assert_eq!(pad(250., 190.), Some(4));
        assert_eq!(pad(350., 190.), Some(8));
    }

    #[test]
    fn sources_release_independently_and_reconnect_neutral() {
        let mut c = Controls::default();
        c.touch(1, Some(256));
        c.key(3, 256, true);
        c.key(4, 1, true);
        c.stick(3, 0.49, -0.8);
        assert_eq!(c.mask(), 273);
        c.cancel();
        c.stick(3, 0.6, -0.4);
        assert_eq!(c.mask(), 401);
        c.key(3, 256, false);
        c.stick(3, 0.3, 0.2);
        assert_eq!(c.mask(), 1);
        c.unplug(4);
        c.key(4, 8, true);
        assert_eq!(c.mask(), 8);
    }

    #[test]
    fn short_tap_is_latched_once_and_pause_discards_pending_input() {
        let mut s = Snapshot::default();
        s.update(8, false);
        s.update(0, false);
        assert_eq!(s.take(), (false, 8, 0));
        assert_eq!(s.take(), (false, 0, 0));
        s.update(1, false);
        s.update(0, true);
        assert_eq!(s.take(), (true, 0, 0));
    }

    #[test]
    fn gba_shoulders_and_extended_face_diamond_hit_cleanly() {
        // Layout 1 (GBA): top shoulder strip [0..36] maps L=1024, R=2048, D-pad/A/B shifted +42px.
        let gba = |x, y| hit_layout(x, y, 600., 50., 252., 1);
        assert_eq!(gba(40., 18.), 1024);
        assert_eq!(gba(560., 18.), 2048);
        assert_eq!(gba(135., 42. + 10.), 128 | 16);
        assert_eq!(gba(567., 42. + 55.), 256);
        assert_eq!(gba(498., 42. + 95.), 1);

        // Layout 2 (PCE/WS): adds 4-button diamond X=512, Y=2, B=1, A=256 alongside L/R.
        let ext = |x, y| hit_layout(x, y, 600., 50., 252., 2);
        let cx = 600. - 1.35 * 50.;
        let cy = 42. + 1.5 * 50.;
        let r = 0.75 * 50.;
        assert_eq!(ext(cx, cy - r), 512);
        assert_eq!(ext(cx - r, cy), 2);
        assert_eq!(ext(cx + r, cy), 256);
        assert_eq!(ext(cx, cy + r), 1);
        assert_eq!(ext(20., 18.), 1024);
        assert_eq!(ext(580., 18.), 2048);
    }

    #[test]
    fn psp_and_n64_3d_layouts_support_analog_triggers_and_c_pad() {
        let mut c = Controls::default();
        // PSP Layout 3: L, Toggle, R, Left Analog drag, △/□/×/○ diamond
        assert_eq!(
            hit_layout_rich(30., 18., 600., 50., 252., 3, true),
            HitResult::Buttons(1024)
        );
        assert_eq!(
            hit_layout_rich(140., 18., 600., 50., 252., 3, true),
            HitResult::ToggleLeftMode
        );
        assert_eq!(
            hit_layout_rich(560., 18., 600., 50., 252., 3, true),
            HitResult::Buttons(2048)
        );
        let HitResult::LeftStick(mid_x, mid_y) =
            hit_layout_rich(105., 42. + 75., 600., 50., 252., 3, true)
        else {
            panic!("expected proportional LeftStick on PSP layout");
        };
        assert!((16000..18000).contains(&mid_x) && mid_y == 0);
        let HitResult::LeftStick(lx, ly) = hit_layout_rich(135., 42. + 75., 600., 50., 252., 3, true)
        else {
            panic!("expected clamped LeftStick on PSP layout");
        };
        assert_eq!((lx, ly), (i16::MAX, 0));
        c.touch_left_analog(9, Some((lx, ly)));
        assert!(c.owns_left_stick(9));
        assert!(!c.owns_right_stick(9));
        assert_eq!(c.state(), (0, i16::MAX, 0, 0, 0));
        c.touch_left_analog(9, None);
        assert_eq!(c.state(), (0, 0, 0, 0, 0));

        // N64 Layout 4: L, Z (4096), R, C-pad right-analog, B=2, A=1, Start=8
        assert_eq!(
            hit_layout_rich(120., 18., 600., 50., 252., 4, true),
            HitResult::Buttons(4096)
        );
        let HitResult::RightStick(rx, ry) =
            hit_layout_rich(600. - 1.55 * 50., 42. + 0.20 * 50., 600., 50., 252., 4, true)
        else {
            panic!("expected RightStick on N64 C-pad");
        };
        assert_eq!((rx, ry), (0, -i16::MAX));
        c.touch_right_analog(11, Some((rx, ry)));
        assert!(c.owns_right_stick(11));
        assert_eq!(c.state(), (0, 0, 0, 0, -i16::MAX));
        c.touch_right_analog(11, None);
        assert!(!c.owns_right_stick(11));

        let mut snap = Snapshot::default();
        snap.update_full(1024, 1234, -5678, 0, -32767, false);
        assert_eq!(snap.take_full(), (false, 1024, 1024, 1234, -5678, 0, -32767));
        assert_eq!(
            hit_layout_rich(600. - 2.25 * 50., 42. + 2.22 * 50., 600., 50., 252., 4, true),
            HitResult::Buttons(2)
        );
        assert_eq!(
            hit_layout_rich(600. - 0.85 * 50., 42. + 2.02 * 50., 600., 50., 252., 4, true),
            HitResult::Buttons(1)
        );
        assert_eq!(
            hit_layout_rich(300., 235., 600., 50., 252., 4, true),
            HitResult::Buttons(8)
        );

        // Physical right stick also feeds N64/PSP state cleanly.
        c.right_stick(3, -1.0, 0.5);
        assert_eq!(c.state().3, -i16::MAX);
        assert!(c.state().4 > 16000);
        c.unplug(3);
        assert_eq!(c.state(), (0, 0, 0, 0, 0));

        // PS1 Layout 5: L1/L2, ToggleLeftMode, R2/R1 + PlayStation face diamond.
        assert_eq!(
            hit_layout_rich(20., 18., 600., 50., 252., 5, false),
            HitResult::Buttons(1024)
        );
        assert_eq!(
            hit_layout_rich(80., 18., 600., 50., 252., 5, false),
            HitResult::Buttons(4096)
        );
        assert_eq!(
            hit_layout_rich(135., 18., 600., 50., 252., 5, false),
            HitResult::ToggleLeftMode
        );
        assert_eq!(
            hit_layout_rich(520., 18., 600., 50., 252., 5, false),
            HitResult::Buttons(8192)
        );
        assert_eq!(
            hit_layout_rich(580., 18., 600., 50., 252., 5, false),
            HitResult::Buttons(2048)
        );
        // Stylus mapping over contain-fitted 256x384 NDS dual-screen frame inside 400x300 box:
        // Fitted image width = 300 * (256/384) = 200 (x: 100..=300, y: 0..=300).
        assert_eq!(
            map_viewport_pointer(50., 150., 0., 0., 400., 300., 256., 384., true),
            None
        );
        assert_eq!(
            map_viewport_pointer(200., 225., 0., 0., 400., 300., 256., 384., true),
            Some((0, 16384))
        );
        // Drag outside image clamps cleanly when require_inside=false.
        assert_eq!(
            map_viewport_pointer(50., 350., 0., 0., 400., 300., 256., 384., false),
            Some((-i16::MAX, i16::MAX))
        );
        snap.set_pointer(Some((0, 16384)));
        assert_eq!(snap.take_with_pointer().7, Some((0, 16384)));
    }

    #[test]
    fn phase2c_multi_gamepad_per_core_remap_deadzone_and_motion_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // 1. Per-core button remapping & conflict swap persisted to disk
        let mut maps = load_input_maps(root);
        let swapped = maps.assign_and_swap("nes", "a", "east");
        assert_eq!(swapped, Some(("b".to_owned(), "south".to_owned())));
        save_input_maps(root, &maps).unwrap();
        let loaded = load_input_maps(root);
        // Physical BUTTON_B (raw=1, east) now triggers Libretro A (256); physical BUTTON_A (raw=256, south) triggers Libretro B (1).
        assert_eq!(loaded.resolve_android_mask("nes", 0, 1, false), 256);
        assert_eq!(loaded.resolve_android_mask("nes", 0, 256, false), 1);
        // SNES remains untouched: default BUTTON_A -> 256
        assert_eq!(loaded.resolve_android_mask("snes", 2, 256, false), 256);

        // PS1 / PSP × ↔ ○ swap works independently even without saved override
        assert_eq!(loaded.resolve_android_mask("ps1", 5, 256, true), 1);
        assert_eq!(loaded.resolve_android_mask("ps1", 5, 1, true), 256);

        // 2. P1–P4 multi-gamepad routing + device assignment override
        let mut ctrls = Controls::default();
        ctrls.set_deadzone_pct(25);
        ctrls.raw_pad_key(10, 256, true); // Pad #10 -> Auto P1
        ctrls.raw_pad_key(20, 1, true);   // Pad #20 -> Auto P2
        ctrls.stick(20, 0.20, 0.0);       // Below 25% deadzone -> neutral 0
        ctrls.stick(10, 0.90, 0.0);       // Above 25% deadzone -> non-zero
        let ports = ctrls.all_ports_state("nes", 0, &loaded, false);
        assert_eq!(ports[0].0, 128 | 1); // remapped NES A<->B plus left-stick right (128) on P1
        assert!(ports[0].1 > 20000);
        assert_eq!(ports[1].0, 256); // P2 independent
        assert_eq!((ports[1].1, ports[1].2), (0, 0));

        // Explicit reassign Pad #20 -> P4
        ctrls.set_device_port(20, Some(3));
        let ports_reassigned = ctrls.all_ports_state("nes", 0, &loaded, false);
        assert_eq!(ports_reassigned[1].0, 0);
        assert_eq!(ports_reassigned[3].0, 256);

        // 3. Snapshot multi-port coalescing
        let mut snap = Snapshot::default();
        snap.update_ports(ports_reassigned, false);
        let (_, taken, _) = snap.take_ports_with_pointer();
        assert_eq!(taken[0].held, 128 | 1);
        assert_eq!(taken[0].pressed, 128 | 1);
        assert_eq!(taken[3].held, 256);
        assert_eq!(taken[3].pressed, 256);

        // 4. 6-axis motion + right-stick tilt + calibration bias
        let s = build_sensor_state(
            true,
            [1.0, 9.81, 0.0, 0.1, 0.2, 0.3],
            true,
            i16::MAX,
            0,
            MotionCalibration {
                bias_ax: 1.0,
                bias_ay: 0.0,
                bias_az: 0.0,
            },
        );
        assert!((s[0] - 6.5).abs() < 0.05);
        assert!((s[1] - 9.81).abs() < 0.05);
        assert!(s[4] > 0.4);

        // 5. Canonical pad code conversions & platform reset
        assert_eq!(android_raw_bit_to_code(65536), Some("l3"));
        assert_eq!(pad_code_label("south", "ps", false), "×");
        assert_eq!(pad_code_label("east", "switch", true), "A");
        let mut reset_maps = loaded.clone();
        reset_maps.reset_platform("nes");
        assert_eq!(reset_maps.resolve_android_mask("nes", 0, 256, false), 256);

        // 6. Dual/top-only screen touch suppression aligns with PC desktop rules
        assert!(!stylus_allowed_for_layout("nds", 1, ""));
        assert!(stylus_allowed_for_layout("nds", 2, ""));
        assert!(!stylus_allowed_for_layout("3ds", 2, ""));
        assert!(stylus_allowed_for_layout("3ds", 3, ""));
        assert!(!stylus_allowed_for_layout("wiiu", 0, "TV"));
        assert!(!stylus_allowed_for_layout("wiiu", 0, "Default Screen"));
        assert!(stylus_allowed_for_layout("wiiu", 0, "Both Screens"));
        assert!(stylus_allowed_for_layout("wiiu", 0, "GamePad Screen"));
    }

    #[test]
    fn switch_pro_layout_supports_asymmetric_sticks_dpad_nintendo_abxy_and_l3_r3() {
        let w = 600.0;
        let u = 50.0;
        let bottom = 42.0 + 4.0 * u;
        let extra = 42.0;

        // Top bar: L / ZL / ZR / R
        assert_eq!(hit_layout_rich(25.0, 18.0, w, u, bottom, 7, true), HitResult::Buttons(1024));
        assert_eq!(hit_layout_rich(100.0, 18.0, w, u, bottom, 7, true), HitResult::Buttons(4096));
        assert_eq!(hit_layout_rich(w - 100.0, 18.0, w, u, bottom, 7, true), HitResult::Buttons(8192));
        assert_eq!(hit_layout_rich(w - 25.0, 18.0, w, u, bottom, 7, true), HitResult::Buttons(2048));

        // Left Stick upper-left (0.86u, extra + 0.78u) + D-Pad lower-left (2.02u, extra + 1.98u) simultaneously
        let HitResult::LeftStick(lx, ly) =
            hit_layout_rich(0.86 * u + 0.68 * u, extra + 0.78 * u, w, u, bottom, 7, true)
        else {
            panic!("expected Switch Pro LeftStick");
        };
        assert_eq!((lx, ly), (i16::MAX, 0));
        assert_eq!(
            hit_layout_rich(2.02 * u, extra + 1.44 * u, w, u, bottom, 7, true),
            HitResult::Buttons(16)
        );
        assert_eq!(
            hit_layout_rich(2.02 * u, extra + 2.52 * u, w, u, bottom, 7, true),
            HitResult::Buttons(32)
        );
        assert_eq!(
            hit_layout_rich(1.48 * u, extra + 1.98 * u, w, u, bottom, 7, true),
            HitResult::Buttons(64)
        );
        assert_eq!(
            hit_layout_rich(2.56 * u, extra + 1.98 * u, w, u, bottom, 7, true),
            HitResult::Buttons(128)
        );

        // Right upper Nintendo diamond X(512)/Y(2)/A(256)/B(1)
        let fx = w - 1.00 * u;
        let fy = extra + 0.90 * u;
        assert_eq!(hit_layout_rich(fx, fy - 0.54 * u, w, u, bottom, 7, true), HitResult::Buttons(512));
        assert_eq!(hit_layout_rich(fx - 0.54 * u, fy, w, u, bottom, 7, true), HitResult::Buttons(2));
        assert_eq!(hit_layout_rich(fx + 0.54 * u, fy, w, u, bottom, 7, true), HitResult::Buttons(256));
        assert_eq!(hit_layout_rich(fx, fy + 0.54 * u, w, u, bottom, 7, true), HitResult::Buttons(1));

        // Right Stick lower-right (width - 2.00u, extra + 2.02u)
        let HitResult::RightStick(rx, ry) =
            hit_layout_rich(w - 2.00 * u, extra + 2.02 * u - 0.68 * u, w, u, bottom, 7, true)
        else {
            panic!("expected Switch Pro RightStick");
        };
        assert_eq!((rx, ry), (0, -i16::MAX));

        // Bottom strip: L3 / - / + / R3
        let by = bottom - 18.0;
        assert_eq!(hit_layout_rich(w / 2.0 - 114.0, by, w, u, bottom, 7, true), HitResult::Buttons(16384));
        assert_eq!(hit_layout_rich(w / 2.0 - 44.0, by, w, u, bottom, 7, true), HitResult::Buttons(4));
        assert_eq!(hit_layout_rich(w / 2.0 + 44.0, by, w, u, bottom, 7, true), HitResult::Buttons(8));
        assert_eq!(hit_layout_rich(w / 2.0 + 114.0, by, w, u, bottom, 7, true), HitResult::Buttons(32768));

        // Physical gamepad L2/R2 map to ZL(4096)/ZR(8192) on Switch Pro layout
        assert_eq!(default_gamepad_bit(16384, 7), 4096);
        assert_eq!(default_gamepad_bit(32768, 7), 8192);
    }
}
