#![cfg_attr(not(target_os = "android"), allow(dead_code))]
//! 多指触摸虚拟手柄状态机：
//! - 10 指独立追踪（每个 `pointer_id` 拥有独立归属，与核心触摸屏不冲突）
//! - 浮动摇杆动态圆心 + 径向死区 + 八角限位输出
//! - 八向极坐标连续滑移十字键 + 可调斜角容差 + 滑向触觉微震
//! - 双键弦桥接 (`Y+B` / `B+A` / `LP+LK` 等)
//! - 智能锁定肩键/Z/PSV背触 (Hold-Latch: <260ms 轻点锁存，长按松手即释)
//! - Turbo 连发调度 & 3 秒无触摸自动淡出

use crate::pad_spec::{
    ControlKind, ResolvedControl, SolvedPadLayout, BIT_DOWN, BIT_LEFT, BIT_RIGHT, BIT_UP,
};
use std::collections::{BTreeSet, HashMap};

const STICK_HIT_PAD_FACTOR: f32 = 0.58;
const STICK_FLOAT_DRIFT_FACTOR: f32 = 0.30;
const DPAD_CAPTURED_RADIUS_FACTOR: f32 = 1.65;
const LATCH_TAP_MS: u64 = 260;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HapticEvent {
    /// 普通按键 / 键盘按键按下
    Press,
    /// 十字键滑移切换方向时的轻触反馈
    DirectionStep,
    /// L2/R2/Z/Turbo 锁存或解锁触发
    LatchToggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadAction {
    ToggleSplitScreen,
    ToggleFlashBar,
    ToggleSoftKeyboard,
    TogglePsvRearLatch,
}

#[derive(Clone, Copy, Debug)]
enum FingerState {
    Dpad {
        ctrl_idx: usize,
        dir_mask: u16,
    },
    Stick {
        ctrl_idx: usize,
        is_right: bool,
        origin_x: f32,
        origin_y: f32,
        ring_dx: f32,
        ring_dy: f32,
        axes: (i16, i16),
    },
    Button {
        ctrl_idx: Option<usize>,
        bit_mask: u16,
        key: Option<&'static str>,
        c_dir: Option<(i8, i8)>,
        down_ms: u64,
        latch_bit: Option<u16>,
        was_latched_on_down: bool,
        held_for_drag: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TouchSnapshot {
    pub bits: u16,
    pub latched_bits: u16,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
    pub held_keys: Vec<&'static str>,
    pub turbo_armed: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct VisualControlState {
    pub pressed: bool,
    pub latched: bool,
    /// 动态摇杆中心相对基准槽位的偏移（逻辑像素）
    pub ring_dx: f32,
    pub ring_dy: f32,
    /// 摇杆帽归一化偏移 `[-1.0, 1.0]`
    pub knob_x: f32,
    pub knob_y: f32,
}

pub struct TouchPadEngine {
    fingers: HashMap<i32, FingerState>,
    latched_bits: u16,
    pub turbo_armed: bool,
    pub floating_stick: bool,
    pub chord_bridge: bool,
    pub deadzone_pct: u8,
    pub diagonal_bias: u8, // 0=30°紧凑, 1=45°均衡, 2=52°格斗宽斜
    last_activity_ms: u64,
    pub pending_haptics: Vec<HapticEvent>,
    pub pending_actions: Vec<PadAction>,
}

impl Default for TouchPadEngine {
    fn default() -> Self {
        Self {
            fingers: HashMap::new(),
            latched_bits: 0,
            turbo_armed: false,
            floating_stick: true,
            chord_bridge: true,
            deadzone_pct: 15,
            diagonal_bias: 1,
            last_activity_ms: 0,
            pending_haptics: Vec::new(),
            pending_actions: Vec::new(),
        }
    }
}

impl TouchPadEngine {
    pub fn clear_all(&mut self) {
        self.fingers.clear();
        self.latched_bits = 0;
        self.pending_haptics.clear();
        self.pending_actions.clear();
    }

    #[cfg(test)]
    pub fn owns_finger(&self, id: i32) -> bool {
        self.fingers.contains_key(&id)
    }

    pub fn is_idle_faded(&self, now_ms: u64, enabled: bool) -> bool {
        enabled
            && self.fingers.is_empty()
            && self.last_activity_ms > 0
            && now_ms.saturating_sub(self.last_activity_ms) >= 3000
    }

    pub fn note_activity(&mut self, now_ms: u64) {
        self.last_activity_ms = now_ms.max(1);
    }

    pub fn reset_activity(&mut self) {
        self.last_activity_ms = 0;
    }

    /// 返回当前点是否命中任意虚拟控件；返回 `true` 时触屏事件由虚拟手柄独占（优先于底层触屏）。
    pub fn on_pointer_down(
        &mut self,
        id: i32,
        x: f32,
        y: f32,
        now_ms: u64,
        layout: &SolvedPadLayout,
    ) -> bool {
        self.note_activity(now_ms);
        let Some(hit) = self.hit_test_initial(x, y, layout) else {
            return false;
        };
        match hit {
            InitialHit::Dpad { ctrl_idx, dir_mask } => {
                self.fingers.insert(
                    id,
                    FingerState::Dpad {
                        ctrl_idx,
                        dir_mask,
                    },
                );
                if dir_mask != 0 {
                    self.pending_haptics.push(HapticEvent::Press);
                }
            }
            InitialHit::Stick { ctrl_idx, is_right } => {
                let c = &layout.controls[ctrl_idx];
                let r_throw = (c.w.min(c.h) * 0.45).max(16.0);
                let (origin_x, origin_y, ring_dx, ring_dy) = if self.floating_stick {
                    let max_shift = r_throw * STICK_FLOAT_DRIFT_FACTOR;
                    let dx = (x - c.cx).clamp(-max_shift, max_shift);
                    let dy = (y - c.cy).clamp(-max_shift, max_shift);
                    (x, y, dx, dy)
                } else {
                    (c.cx, c.cy, 0.0, 0.0)
                };
                let (axes, _, _) = self.eval_stick(c, origin_x, origin_y, x, y);
                self.fingers.insert(
                    id,
                    FingerState::Stick {
                        ctrl_idx,
                        is_right,
                        origin_x,
                        origin_y,
                        ring_dx,
                        ring_dy,
                        axes,
                    },
                );
                self.pending_haptics.push(HapticEvent::Press);
            }
            InitialHit::ActionToggle(tag) => {
                self.fingers.insert(
                    id,
                    FingerState::Button {
                        ctrl_idx: None,
                        bit_mask: 0,
                        key: None,
                        c_dir: None,
                        down_ms: now_ms,
                        latch_bit: None,
                        was_latched_on_down: false,
                        held_for_drag: false,
                    },
                );
                match tag {
                    1 => {
                        self.turbo_armed = !self.turbo_armed;
                        self.pending_haptics.push(HapticEvent::LatchToggle);
                    }
                    2 => self.pending_actions.push(PadAction::ToggleSplitScreen),
                    3 => self.pending_actions.push(PadAction::ToggleFlashBar),
                    4 => self.pending_actions.push(PadAction::ToggleSoftKeyboard),
                    5 => {
                        self.pending_actions.push(PadAction::TogglePsvRearLatch);
                        self.pending_haptics.push(HapticEvent::LatchToggle);
                    }
                    _ => {}
                }
            }
            InitialHit::Button {
                ctrl_idx,
                bit_mask,
                key,
                c_dir,
                latch_bit,
            } => {
                let was_latched_on_down = latch_bit.is_some_and(|b| self.latched_bits & b != 0);
                self.fingers.insert(
                    id,
                    FingerState::Button {
                        ctrl_idx,
                        bit_mask,
                        key,
                        c_dir,
                        down_ms: now_ms,
                        latch_bit,
                        was_latched_on_down,
                        held_for_drag: false,
                    },
                );
                self.pending_haptics.push(HapticEvent::Press);
            }
        }
        true
    }

    pub fn on_pointer_move(
        &mut self,
        id: i32,
        x: f32,
        y: f32,
        now_ms: u64,
        layout: &SolvedPadLayout,
    ) -> bool {
        let Some(prev) = self.fingers.get(&id).copied() else {
            return false;
        };
        self.note_activity(now_ms);
        match prev {
            FingerState::Dpad {
                ctrl_idx,
                dir_mask: prev_mask,
            } => {
                if let Some(c) = layout.controls.get(ctrl_idx) {
                    let half = (c.w.max(c.h) * 0.5).max(16.0);
                    let dx = x - c.cx;
                    let dy = y - c.cy;
                    let dir_mask = if dx.abs() <= half * DPAD_CAPTURED_RADIUS_FACTOR
                        && dy.abs() <= half * DPAD_CAPTURED_RADIUS_FACTOR
                    {
                        self.eval_dpad(dx, dy, half)
                    } else {
                        0
                    };
                    if dir_mask != prev_mask && dir_mask != 0 {
                        self.pending_haptics.push(HapticEvent::DirectionStep);
                    }
                    self.fingers.insert(
                        id,
                        FingerState::Dpad {
                            ctrl_idx,
                            dir_mask,
                        },
                    );
                }
            }
            FingerState::Stick {
                ctrl_idx,
                is_right,
                origin_x,
                origin_y,
                ring_dx,
                ring_dy,
                ..
            } => {
                if let Some(c) = layout.controls.get(ctrl_idx) {
                    let (axes, _, _) = self.eval_stick(c, origin_x, origin_y, x, y);
                    self.fingers.insert(
                        id,
                        FingerState::Stick {
                            ctrl_idx,
                            is_right,
                            origin_x,
                            origin_y,
                            ring_dx,
                            ring_dy,
                            axes,
                        },
                    );
                }
            }
            FingerState::Button {
                ctrl_idx: Some(_),
                down_ms,
                ..
            } => {
                // 允许连滑桥接 (`B -> B+A -> A`) 与滑离空白区自动释放 (`0`)
                match self.hit_face_or_button(x, y, layout) {
                    Some((nidx, bit_mask, key, c_dir, latch_bit)) => {
                        let prev_bit = match prev {
                            FingerState::Button { bit_mask, .. } => bit_mask,
                            _ => 0,
                        };
                        if bit_mask != prev_bit && bit_mask != 0 {
                            self.pending_haptics.push(HapticEvent::DirectionStep);
                        }
                        self.fingers.insert(
                            id,
                            FingerState::Button {
                                ctrl_idx: nidx,
                                bit_mask,
                                key,
                                c_dir,
                                down_ms,
                                latch_bit,
                                was_latched_on_down: false,
                                held_for_drag: true,
                            },
                        );
                    }
                    None => {
                        self.fingers.insert(
                            id,
                            FingerState::Button {
                                ctrl_idx: None,
                                bit_mask: 0,
                                key: None,
                                c_dir: None,
                                down_ms,
                                latch_bit: None,
                                was_latched_on_down: false,
                                held_for_drag: true,
                            },
                        );
                    }
                }
            }
            FingerState::Button {
                ctrl_idx: None,
                latch_bit: None,
                held_for_drag: true,
                down_ms,
                ..
            } => {
                if let Some((nidx, bit_mask, key, c_dir, latch_bit)) =
                    self.hit_face_or_button(x, y, layout)
                {
                    if bit_mask != 0 {
                        self.pending_haptics.push(HapticEvent::DirectionStep);
                    }
                    self.fingers.insert(
                        id,
                        FingerState::Button {
                            ctrl_idx: nidx,
                            bit_mask,
                            key,
                            c_dir,
                            down_ms,
                            latch_bit,
                            was_latched_on_down: false,
                            held_for_drag: true,
                        },
                    );
                }
            }
            FingerState::Button { .. } => {}
        }
        true
    }

    pub fn on_pointer_up(&mut self, id: i32, now_ms: u64) -> bool {
        let Some(prev) = self.fingers.remove(&id) else {
            return false;
        };
        self.note_activity(now_ms);
        if let FingerState::Button {
            down_ms,
            latch_bit: Some(bit),
            was_latched_on_down,
            held_for_drag: false,
            ..
        } = prev
        {
            let elapsed = now_ms.saturating_sub(down_ms);
            if elapsed <= LATCH_TAP_MS {
                if was_latched_on_down {
                    self.latched_bits &= !bit;
                } else {
                    self.latched_bits |= bit;
                }
                self.pending_haptics.push(HapticEvent::LatchToggle);
            } else {
                // 长按暂用后松手，一律取消锁存，符合单手临时拉盾/瞄准直觉
                self.latched_bits &= !bit;
            }
        }
        true
    }

    pub fn snapshot(&self, layout: &SolvedPadLayout) -> TouchSnapshot {
        let mut bits = self.latched_bits;
        let (mut lx, mut ly) = (0i16, 0i16);
        let (mut rx, mut ry) = (0i16, 0i16);
        let mut keys = BTreeSet::new();

        for st in self.fingers.values() {
            match *st {
                FingerState::Dpad { dir_mask, .. } => bits |= dir_mask,
                FingerState::Stick {
                    is_right, axes, ..
                } => {
                    if is_right {
                        if rx == 0 && ry == 0 {
                            rx = axes.0;
                            ry = axes.1;
                        }
                    } else if lx == 0 && ly == 0 {
                        lx = axes.0;
                        ly = axes.1;
                    }
                }
                FingerState::Button {
                    bit_mask,
                    key,
                    c_dir,
                    ..
                } => {
                    bits |= bit_mask;
                    if let Some(k) = key {
                        keys.insert(k);
                    }
                    if let Some((cx, cy)) = c_dir {
                        if cx != 0 {
                            rx = if cx < 0 { -i16::MAX } else { i16::MAX };
                        }
                        if cy != 0 {
                            ry = if cy < 0 { -i16::MAX } else { i16::MAX };
                        }
                    }
                }
            }
        }

        // 无 Turbo 时直接输出；有 Turbo 时按 10Hz 节奏在调用端帧同步脉冲
        let _ = layout;
        TouchSnapshot {
            bits,
            latched_bits: self.latched_bits,
            lx,
            ly,
            rx,
            ry,
            held_keys: keys.into_iter().collect(),
            turbo_armed: self.turbo_armed,
        }
    }

    pub fn apply_turbo_mask(bits: u16, turbo_mask: u16, frame_tick: u64) -> u16 {
        if turbo_mask == 0 || (frame_tick / 3).is_multiple_of(2) {
            bits
        } else {
            bits & !turbo_mask
        }
    }

    pub fn turbo_mask_for_layout(layout: &SolvedPadLayout) -> u16 {
        layout
            .controls
            .iter()
            .filter(|c| c.turbo_capable)
            .fold(0u16, |acc, c| acc | c.bit)
    }

    #[cfg(test)]
    pub fn visual_states(
        &self,
        layout: &SolvedPadLayout,
        psv_rear_latched: bool,
    ) -> Vec<VisualControlState> {
        let mut out = Vec::with_capacity(layout.controls.len());
        self.visual_states_into(layout, psv_rear_latched, &mut out);
        out
    }

    pub fn visual_states_into(
        &self,
        layout: &SolvedPadLayout,
        psv_rear_latched: bool,
        out: &mut Vec<VisualControlState>,
    ) {
        out.clear();
        let mut active_bits = 0u16;
        let mut active_keys: BTreeSet<&'static str> = BTreeSet::new();
        let mut lstick_vis = None;
        let mut rstick_vis = None;
        let mut active_action: u8 = 0;

        for st in self.fingers.values() {
            match *st {
                FingerState::Dpad { dir_mask, .. } => active_bits |= dir_mask,
                FingerState::Stick {
                    is_right,
                    ring_dx,
                    ring_dy,
                    axes,
                    ..
                } => {
                    let kx = (f32::from(axes.0) / f32::from(i16::MAX)).clamp(-1.0, 1.0);
                    let ky = (f32::from(axes.1) / f32::from(i16::MAX)).clamp(-1.0, 1.0);
                    if is_right {
                        rstick_vis = Some((ring_dx, ring_dy, kx, ky));
                    } else {
                        lstick_vis = Some((ring_dx, ring_dy, kx, ky));
                    }
                }
                FingerState::Button {
                    ctrl_idx,
                    bit_mask,
                    key,
                    ..
                } => {
                    active_bits |= bit_mask;
                    if let Some(k) = key {
                        active_keys.insert(k);
                    }
                    if let Some(idx) = ctrl_idx {
                        if let Some(c) = layout.controls.get(idx) {
                            if let ControlKind::ActionToggle(t) = c.kind {
                                active_action |= 1 << t;
                            }
                        }
                    }
                }
            }
        }

        out.extend(layout.controls.iter().map(|c| match c.kind {
                ControlKind::Dpad => VisualControlState {
                    pressed: active_bits & (BIT_UP | BIT_DOWN | BIT_LEFT | BIT_RIGHT) != 0,
                    latched: false,
                    ring_dx: 0.0,
                    ring_dy: 0.0,
                    knob_x: match (
                        active_bits & BIT_LEFT != 0,
                        active_bits & BIT_RIGHT != 0,
                    ) {
                        (true, false) => -1.0,
                        (false, true) => 1.0,
                        _ => 0.0,
                    },
                    knob_y: match (
                        active_bits & BIT_UP != 0,
                        active_bits & BIT_DOWN != 0,
                    ) {
                        (true, false) => -1.0,
                        (false, true) => 1.0,
                        _ => 0.0,
                    },
                },
                ControlKind::LeftStick => {
                    let (rdx, rdy, kx, ky) = lstick_vis.unwrap_or((0.0, 0.0, 0.0, 0.0));
                    VisualControlState {
                        pressed: lstick_vis.is_some(),
                        latched: false,
                        ring_dx: rdx,
                        ring_dy: rdy,
                        knob_x: kx,
                        knob_y: ky,
                    }
                }
                ControlKind::RightStick => {
                    let (rdx, rdy, kx, ky) = rstick_vis.unwrap_or((0.0, 0.0, 0.0, 0.0));
                    VisualControlState {
                        pressed: rstick_vis.is_some(),
                        latched: false,
                        ring_dx: rdx,
                        ring_dy: rdy,
                        knob_x: kx,
                        knob_y: ky,
                    }
                }
                ControlKind::PushButton => {
                    let latched = c.is_latch && (self.latched_bits & c.bit != 0);
                    let pressed = (c.bit != 0 && (active_bits & c.bit) != 0)
                        || c.keyboard_key.is_some_and(|k| active_keys.contains(k));
                    VisualControlState {
                        pressed: pressed || latched,
                        latched,
                        ring_dx: 0.0,
                        ring_dy: 0.0,
                        knob_x: 0.0,
                        knob_y: 0.0,
                    }
                }
                ControlKind::RightStickDir(dx, dy) => {
                    let pressed = self.fingers.values().any(|f| {
                        matches!(
                            f,
                            FingerState::Button {
                                c_dir: Some((cdx, cdy)),
                                ..
                            } if *cdx == dx && *cdy == dy
                        )
                    });
                    VisualControlState {
                        pressed,
                        latched: false,
                        ring_dx: 0.0,
                        ring_dy: 0.0,
                        knob_x: 0.0,
                        knob_y: 0.0,
                    }
                }
                ControlKind::ActionToggle(tag) => {
                    let latched = (tag == 1 && self.turbo_armed) || (tag == 5 && psv_rear_latched);
                    VisualControlState {
                        pressed: latched || (active_action & (1 << tag) != 0),
                        latched,
                        ring_dx: 0.0,
                        ring_dy: 0.0,
                        knob_x: 0.0,
                        knob_y: 0.0,
                    }
                }
            }));
    }

    fn eval_dpad(&self, dx: f32, dy: f32, half: f32) -> u16 {
        let r = dx.hypot(dy);
        if r < half * 0.18 {
            return 0;
        }
        // 斜角判定容差：0=30°(偏4向RPG), 1=45°(均衡), 2=52°(格斗搓招宽斜角)
        let diag_ratio = match self.diagonal_bias {
            0 => 0.532, // tan(28°)
            2 => 0.325, // tan(18°)
            _ => 0.414, // tan(22.5°)
        };
        let ax = dx.abs();
        let ay = dy.abs();
        let h_bit = if dx < 0.0 { BIT_LEFT } else { BIT_RIGHT };
        let v_bit = if dy < 0.0 { BIT_UP } else { BIT_DOWN };
        if ax >= ay {
            if ay / ax.max(1e-4) >= diag_ratio {
                h_bit | v_bit
            } else {
                h_bit
            }
        } else if ax / ay.max(1e-4) >= diag_ratio {
            h_bit | v_bit
        } else {
            v_bit
        }
    }

    fn eval_stick(
        &self,
        ctrl: &ResolvedControl,
        origin_x: f32,
        origin_y: f32,
        x: f32,
        y: f32,
    ) -> ((i16, i16), f32, f32) {
        let max_throw = (ctrl.w.min(ctrl.h) * 0.44).max(16.0);
        let mut nx = (x - origin_x) / max_throw;
        let mut ny = (y - origin_y) / max_throw;
        let r = nx.hypot(ny);
        if r > 1.0 {
            nx /= r;
            ny /= r;
        }
        let dz = (f32::from(self.deadzone_pct.clamp(10, 50)) / 100.0).min(0.45);
        let axes = if r <= dz {
            (0, 0)
        } else {
            let scaled = ((r - dz) / (1.0 - dz)).min(1.0);
            let ux = (nx / r) * scaled;
            let uy = (ny / r) * scaled;
            (
                (ux * f32::from(i16::MAX)).round().clamp(-32767.0, 32767.0) as i16,
                (uy * f32::from(i16::MAX)).round().clamp(-32767.0, 32767.0) as i16,
            )
        };
        (axes, nx, ny)
    }

    fn hit_test_initial(&self, x: f32, y: f32, layout: &SolvedPadLayout) -> Option<InitialHit> {
        // 1. 优先命中肩键与动作切换（小区域精准按钮不被大区遮挡）
        for (idx, c) in layout.controls.iter().enumerate() {
            if let ControlKind::ActionToggle(tag) = c.kind {
                if hits_control(c, x, y, 5.0) {
                    return Some(InitialHit::ActionToggle(tag));
                }
            } else if matches!(c.kind, ControlKind::LeftStick | ControlKind::RightStick) {
                let r = (c.w.max(c.h) * STICK_HIT_PAD_FACTOR).max(20.0);
                if (x - c.cx).hypot(y - c.cy) <= r {
                    return Some(InitialHit::Stick {
                        ctrl_idx: idx,
                        is_right: matches!(c.kind, ControlKind::RightStick),
                    });
                }
            } else if matches!(c.kind, ControlKind::Dpad) {
                let half = (c.w.max(c.h) * 0.56).max(22.0);
                if (x - c.cx).abs() <= half && (y - c.cy).abs() <= half {
                    let dir_mask = self.eval_dpad(x - c.cx, y - c.cy, half);
                    return Some(InitialHit::Dpad {
                        ctrl_idx: idx,
                        dir_mask,
                    });
                }
            }
        }

        // 2. 命中双键弦桥接区或独立按键
        if let Some((ctrl_idx, bit_mask, key, c_dir, latch_bit)) =
            self.hit_face_or_button(x, y, layout)
        {
            return Some(InitialHit::Button {
                ctrl_idx,
                bit_mask,
                key,
                c_dir,
                latch_bit,
            });
        }

        None
    }

    #[allow(clippy::type_complexity)]
    fn hit_face_or_button(
        &self,
        x: f32,
        y: f32,
        layout: &SolvedPadLayout,
    ) -> Option<(Option<usize>, u16, Option<&'static str>, Option<(i8, i8)>, Option<u16>)> {
        // 先检查弦桥接区（处于两键中心连线中间 [0.28..0.72] 且距连线很近时触发同时双键）
        if self.chord_bridge {
            for b in &layout.bridges {
                let a = &layout.controls[b.a_idx];
                let bb = &layout.controls[b.b_idx];
                let abx = bb.cx - a.cx;
                let aby = bb.cy - a.cy;
                let len2 = abx * abx + aby * aby;
                if len2 < 1.0 {
                    continue;
                }
                let t = ((x - a.cx) * abx + (y - a.cy) * aby) / len2;
                if (0.35..=0.65).contains(&t) {
                    let px = a.cx + t * abx;
                    let py = a.cy + t * aby;
                    let dist = (x - px).hypot(y - py);
                    if dist <= 0.30 * layout.unit {
                        return Some((Some(b.a_idx), b.combo_bit, None, None, None));
                    }
                }
            }
        }

        let mut best: Option<(f32, usize)> = None;
        for (idx, c) in layout.controls.iter().enumerate() {
            let padding = match c.kind {
                ControlKind::PushButton | ControlKind::RightStickDir(_, _) => 5.0,
                _ => continue,
            };
            if hits_control(c, x, y, padding) {
                let d = (x - c.cx).hypot(y - c.cy);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, idx));
                }
            }
        }
        let (_, idx) = best?;
        let c = &layout.controls[idx];
        match c.kind {
            ControlKind::PushButton => Some((
                Some(idx),
                c.bit,
                c.keyboard_key,
                None,
                c.is_latch.then_some(c.bit).filter(|&b| b != 0),
            )),
            ControlKind::RightStickDir(cx, cy) => {
                Some((Some(idx), 0, None, Some((cx, cy)), None))
            }
            _ => None,
        }
    }
}

enum InitialHit {
    Dpad {
        ctrl_idx: usize,
        dir_mask: u16,
    },
    Stick {
        ctrl_idx: usize,
        is_right: bool,
    },
    Button {
        ctrl_idx: Option<usize>,
        bit_mask: u16,
        key: Option<&'static str>,
        c_dir: Option<(i8, i8)>,
        latch_bit: Option<u16>,
    },
    ActionToggle(u8),
}

fn hits_control(c: &ResolvedControl, x: f32, y: f32, pad: f32) -> bool {
    let hw = c.w * 0.5 + pad;
    let hh = c.h * 0.5 + pad;
    match c.shape {
        crate::pad_spec::ControlShape::Circle => {
            let r = hw.max(hh);
            (x - c.cx).hypot(y - c.cy) <= r
        }
        _ => (x - c.cx).abs() <= hw && (y - c.cy).abs() <= hh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad_spec::{solve_layout, SolveOpts, BIT_A, BIT_B, BIT_L2, BIT_R, BIT_Y};

    #[test]
    fn floating_stick_starts_neutral_then_tracks_and_resets() {
        let layout = solve_layout("ps2", &SolveOpts::default());
        let stick = layout.controls.iter().find(|c| c.id == "lstick").unwrap();
        let mut eng = TouchPadEngine::default();

        // 在摇杆槽位右下偏移处落指：浮动圆心吸附手指，初始归零无漂移！
        let touch_x = stick.cx + 8.0;
        let touch_y = stick.cy + 8.0;
        assert!(eng.on_pointer_down(1, touch_x, touch_y, 100, &layout));
        let s0 = eng.snapshot(&layout);
        assert_eq!((s0.lx, s0.ly), (0, 0));

        // 向上推杆 28px -> 产生明显负 Y 轴推量
        assert!(eng.on_pointer_move(1, touch_x, touch_y - 28.0, 120, &layout));
        let s1 = eng.snapshot(&layout);
        assert!(s1.ly < -18000, "ly={}", s1.ly);

        // 松手回中
        assert!(eng.on_pointer_up(1, 160));
        let s2 = eng.snapshot(&layout);
        assert_eq!((s2.lx, s2.ly), (0, 0));
    }

    #[test]
    fn polar_dpad_captures_glide_across_directions_with_haptics() {
        let layout = solve_layout("arcade", &SolveOpts::default());
        let dpad = layout.controls.iter().find(|c| c.id == "dpad").unwrap();
        let mut eng = TouchPadEngine::default();

        assert!(eng.on_pointer_down(2, dpad.cx - 32.0, dpad.cy, 100, &layout));
        assert_eq!(eng.snapshot(&layout).bits, BIT_LEFT);

        // 连续格斗下前斜搓招，即使滑略超边界仍保持追踪
        eng.pending_haptics.clear();
        assert!(eng.on_pointer_move(2, dpad.cx - 34.0, dpad.cy + 34.0, 120, &layout));
        assert_eq!(eng.snapshot(&layout).bits, BIT_LEFT | BIT_DOWN);
        assert_eq!(eng.pending_haptics.last(), Some(&HapticEvent::DirectionStep));

        assert!(eng.on_pointer_move(2, dpad.cx + 42.0, dpad.cy + 42.0, 140, &layout));
        assert_eq!(eng.snapshot(&layout).bits, BIT_DOWN | BIT_RIGHT);
        assert!(eng.on_pointer_up(2, 180));
        assert_eq!(eng.snapshot(&layout).bits, 0);
    }

    #[test]
    fn chord_bridge_and_hold_latch_work_as_designed() {
        let snes = solve_layout("snes", &SolveOpts::default());
        let btn_y = snes.controls.iter().find(|c| c.id == "btn_y").unwrap();
        let btn_b = snes.controls.iter().find(|c| c.id == "btn_b").unwrap();
        let mut eng = TouchPadEngine::default();

        // 落指 Y 与 B 中间弦桥区
        let mx = (btn_y.cx + btn_b.cx) * 0.5;
        let my = (btn_y.cy + btn_b.cy) * 0.5;
        assert!(eng.on_pointer_down(3, mx, my, 100, &snes));
        assert_eq!(eng.snapshot(&snes).bits, BIT_Y | BIT_B);
        assert!(eng.on_pointer_up(3, 150));

        // 关掉 chord_bridge 时精确点桥区边缘或落单个键不会强行并键
        eng.chord_bridge = false;
        assert!(eng.on_pointer_down(4, btn_b.cx, btn_b.cy, 200, &snes));
        assert_eq!(eng.snapshot(&snes).bits, BIT_B);
        assert!(eng.on_pointer_up(4, 240));

        // PS1 L2 轻点 (<260ms) 锁存，再次轻点解锁；长按 (>260ms) 松手释放
        let ps1 = solve_layout("ps1", &SolveOpts::default());
        let l2 = ps1.controls.iter().find(|c| c.id == "l2").unwrap();
        assert!(eng.on_pointer_down(5, l2.cx, l2.cy, 1000, &ps1));
        assert_eq!(eng.snapshot(&ps1).bits, BIT_L2);
        assert!(eng.on_pointer_up(5, 1120)); // 120ms tap -> latched!
        assert_eq!(eng.snapshot(&ps1).latched_bits, BIT_L2);
        assert_eq!(eng.snapshot(&ps1).bits, BIT_L2);
        // 再次轻点解锁
        assert!(eng.on_pointer_down(5, l2.cx, l2.cy, 1300, &ps1));
        assert!(eng.on_pointer_up(5, 1400));
        assert_eq!(eng.snapshot(&ps1).bits, 0);
        // 长按 400ms 松开即释
        assert!(eng.on_pointer_down(5, l2.cx, l2.cy, 2000, &ps1));
        assert!(eng.on_pointer_up(5, 2400));
        assert_eq!(eng.snapshot(&ps1).bits, 0);
    }

    #[test]
    fn java_flash_gc_n64_emit_exact_platform_inputs() {
        let mut eng = TouchPadEngine::default();
        // J2ME 发送真实键盘字符 '5', '*', '#' 与左右软键 'q', 'w'
        let java = solve_layout("java", &SolveOpts::default());
        for (id, expect_key) in [("j5", "5"), ("j_star", "*"), ("j_hash", "#"), ("j_s1", "q"), ("j_s2", "w"), ("j_ok", "enter")] {
            let k = java.controls.iter().find(|c| c.id == id).unwrap();
            assert!(eng.on_pointer_down(10, k.cx, k.cy, 100, &java));
            assert_eq!(eng.snapshot(&java).held_keys, vec![expect_key]);
            assert!(eng.on_pointer_up(10, 140));
        }

        // GameCube 紫 Z=BIT_R(2048), 大绿 A=BIT_A(256), 黄 C-Stick -> RightStick
        let gc = solve_layout("gc", &SolveOpts::default());
        let gcz = gc.controls.iter().find(|c| c.id == "btn_z").unwrap();
        let gca = gc.controls.iter().find(|c| c.id == "btn_a").unwrap();
        assert_eq!(gcz.bit, BIT_R);
        assert_eq!(gca.bit, BIT_A);
        let cstick = gc.controls.iter().find(|c| c.id == "cstick").unwrap();
        assert!(eng.on_pointer_down(11, cstick.cx, cstick.cy, 200, &gc));
        assert!(eng.on_pointer_move(11, cstick.cx + 26.0, cstick.cy, 220, &gc));
        assert!(eng.snapshot(&gc).rx > 20000);
        assert!(eng.on_pointer_up(11, 250));

        // 空白中心区域命中返回 false -> 留给 Flash/DS/3DS/WiiU 触屏穿透
        let flash = solve_layout("flash", &SolveOpts::default());
        assert!(!eng.on_pointer_down(12, 457.0, 205.0, 300, &flash));
        // 3 秒无操作自动淡出
        assert!(!eng.is_idle_faded(3000, true));
        assert!(eng.is_idle_faded(3300, true));

        // 验证 Turbo 脉宽切换、视觉状态映射与清理接口
        let nes = solve_layout("nes", &SolveOpts::default());
        let turbo_mask = TouchPadEngine::turbo_mask_for_layout(&nes);
        assert_eq!(turbo_mask, BIT_B | BIT_A);
        assert_eq!(TouchPadEngine::apply_turbo_mask(BIT_A | BIT_Y, turbo_mask, 0), BIT_A | BIT_Y);
        assert_eq!(TouchPadEngine::apply_turbo_mask(BIT_A | BIT_Y, turbo_mask, 3), BIT_Y);

        let a_btn = nes.controls.iter().find(|c| c.id == "btn_a").unwrap();
        assert!(eng.on_pointer_down(20, a_btn.cx, a_btn.cy, 4000, &nes));
        assert!(eng.owns_finger(20));
        let vis = eng.visual_states(&nes, false);
        assert_eq!(vis.len(), nes.controls.len());
        eng.clear_all();
        eng.reset_activity();
        assert!(!eng.owns_finger(20));
    }

    #[test]
    fn engine_landscape_nes_instrumented_sequence_zero_and_notched_cutout() {
        for inset in [0.0f32, 24.0] {
            let layout = solve_layout(
                "nes",
                &SolveOpts {
                    canvas_w: 822.85,
                    canvas_h: 411.43,
                    inset_left: inset,
                    inset_right: inset,
                    inset_top: 0.0,
                    inset_bottom: 0.0,
                    landscape: true,
                    size_index: 1,
                    position_index: 0,
                    ..Default::default()
                },
            );
            let mut eng = TouchPadEngine::default();
            // P1 D-Pad upper-right (144) -> + A (400) -> + B (401) -> release A (145) -> cancel (0)
            assert!(eng.on_pointer_down(7, 174.0, 215.0, 100, &layout));
            assert_eq!(eng.snapshot(&layout).bits, 144, "inset={inset}");
            assert!(eng.on_pointer_down(4, 742.0, 244.0, 110, &layout));
            assert_eq!(eng.snapshot(&layout).bits, 400, "inset={inset}");
            assert!(eng.on_pointer_down(1, 672.0, 284.0, 120, &layout));
            assert_eq!(eng.snapshot(&layout).bits, 401, "inset={inset}");
            assert!(eng.on_pointer_up(4, 130));
            assert_eq!(eng.snapshot(&layout).bits, 145, "inset={inset}");
            eng.clear_all();
            assert_eq!(eng.snapshot(&layout).bits, 0);

            // Tap A (256) -> drag out to center (0)
            assert!(eng.on_pointer_down(7, 742.0, 244.0, 200, &layout));
            assert_eq!(eng.snapshot(&layout).bits, 256, "inset={inset}");
            assert!(eng.on_pointer_move(7, 410.0, 210.0, 220, &layout));
            assert_eq!(eng.snapshot(&layout).bits, 0, "inset={inset}");
            assert!(eng.on_pointer_up(7, 230));
        }
    }
}
