#![cfg_attr(not(target_os = "android"), allow(dead_code))]
//! 单一数据源虚拟手柄模板规范与几何求解器：覆盖全部 28 个平台。
//!
//! 坐标系统一使用**全窗口逻辑像素** `(0, 0)..(canvas_w, canvas_h)`，
//! 使渲染视图 (`virtual_pad.slint`) 与多指触摸命中/追踪 (`pad_engine.rs`) 1:1 严格对齐。

use crate::pad_prefs::{CustomPadLayout, GroupTransform};

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub const BIT_B: u16 = 1 << 0;
pub const BIT_Y: u16 = 1 << 1;
pub const BIT_SELECT: u16 = 1 << 2;
pub const BIT_START: u16 = 1 << 3;
pub const BIT_UP: u16 = 1 << 4;
pub const BIT_DOWN: u16 = 1 << 5;
pub const BIT_LEFT: u16 = 1 << 6;
pub const BIT_RIGHT: u16 = 1 << 7;
pub const BIT_A: u16 = 1 << 8;
pub const BIT_X: u16 = 1 << 9;
pub const BIT_L: u16 = 1 << 10;
pub const BIT_R: u16 = 1 << 11;
pub const BIT_L2: u16 = 1 << 12;
pub const BIT_R2: u16 = 1 << 13;
pub const BIT_L3: u16 = 1 << 14;
pub const BIT_R3: u16 = 1 << 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PadTemplateId {
    Classic2Btn,
    AtariSingle,
    GbaShoulder,
    SnesDiamond,
    Sega6Btn,
    Nec6Btn,
    WonderSwan,
    Arcade6Btn,
    N64,
    DualMode3D,
    DualStickPs,
    GameCube,
    NintendoDualStick,
    FlashTouch,
    JavaKeypad,
}

impl PadTemplateId {
    pub fn key(self) -> &'static str {
        match self {
            Self::Classic2Btn => "classic_2btn",
            Self::AtariSingle => "atari_2600",
            Self::GbaShoulder => "gba_shoulder",
            Self::SnesDiamond => "snes_diamond",
            Self::Sega6Btn => "sega_6btn",
            Self::Nec6Btn => "nec_6btn",
            Self::WonderSwan => "wonderswan",
            Self::Arcade6Btn => "arcade_6btn",
            Self::N64 => "n64",
            Self::DualMode3D => "dual_mode_3d",
            Self::DualStickPs => "dual_stick_ps",
            Self::GameCube => "gamecube",
            Self::NintendoDualStick => "nintendo_dual_stick",
            Self::FlashTouch => "flash_touch",
            Self::JavaKeypad => "java_keypad",
        }
    }

    pub fn display_name(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Classic2Btn, true) => "Classic 2-Button",
            (Self::Classic2Btn, false) => "经典双键掌机/红白机",
            (Self::AtariSingle, true) => "Atari Single Fire",
            (Self::AtariSingle, false) => "雅达利单键摇杆",
            (Self::GbaShoulder, true) => "GBA Shoulder",
            (Self::GbaShoulder, false) => "GBA 宽肩双键",
            (Self::SnesDiamond, true) => "SNES / DS 4-Face",
            (Self::SnesDiamond, false) => "超任 / NDS 四键",
            (Self::Sega6Btn, true) => "Sega 6-Button",
            (Self::Sega6Btn, false) => "世嘉弧形六键",
            (Self::Nec6Btn, true) => "PCE / PC-FX 6-Button",
            (Self::Nec6Btn, false) => "NEC 主副六键",
            (Self::WonderSwan, true) => "WonderSwan X/Y Pads",
            (Self::WonderSwan, false) => "WS 双十字键",
            (Self::Arcade6Btn, true) => "Arcade 6-Btn Fight Pad",
            (Self::Arcade6Btn, false) => "街机六键格斗盘",
            (Self::N64, true) => "N64 Octagon & C-Pad",
            (Self::N64, false) => "N64 八角摇杆与C键",
            (Self::DualMode3D, true) => "3D Stick + D-Pad",
            (Self::DualMode3D, false) => "3D 单摇杆+十字同显",
            (Self::DualStickPs, true) => "PS2 / Vita Dual Stick",
            (Self::DualStickPs, false) => "PS 双摇杆布局",
            (Self::GameCube, true) => "GameCube Big-A & C-Stick",
            (Self::GameCube, false) => "NGC 大绿A与C摇杆",
            (Self::NintendoDualStick, true) => "Wii U / 3DS Dual Stick",
            (Self::NintendoDualStick, false) => "任天堂双屏双摇杆",
            (Self::FlashTouch, true) => "Flash Touch & Keys",
            (Self::FlashTouch, false) => "Flash 触屏极简条",
            (Self::JavaKeypad, true) => "J2ME Phone Keypad",
            (Self::JavaKeypad, false) => "J2ME 实体拨号键盘",
        }
    }

    pub fn legacy_pad_layout(self) -> i32 {
        match self {
            Self::Classic2Btn | Self::AtariSingle => 0,
            Self::GbaShoulder => 1,
            Self::SnesDiamond
            | Self::Sega6Btn
            | Self::Nec6Btn
            | Self::WonderSwan
            | Self::Arcade6Btn
            | Self::FlashTouch
            | Self::JavaKeypad => 2,
            Self::DualMode3D => 3,
            Self::N64 => 4,
            Self::DualStickPs => 5,
            Self::GameCube => 6,
            Self::NintendoDualStick => 7,
        }
    }
}

pub fn template_for_platform(platform: &str) -> PadTemplateId {
    match platform {
        "nes" | "gb" | "sms" | "gg" | "ngp" => PadTemplateId::Classic2Btn,
        "atari2600" => PadTemplateId::AtariSingle,
        "gba" => PadTemplateId::GbaShoulder,
        "snes" | "nds" => PadTemplateId::SnesDiamond,
        "megadrive" | "segacd" | "32x" | "saturn" => PadTemplateId::Sega6Btn,
        "pce" | "pcfx" => PadTemplateId::Nec6Btn,
        "wonderswan" => PadTemplateId::WonderSwan,
        "arcade" => PadTemplateId::Arcade6Btn,
        "n64" => PadTemplateId::N64,
        "ps1" | "psp" | "dreamcast" => PadTemplateId::DualMode3D,
        "ps2" | "psv" => PadTemplateId::DualStickPs,
        "gc" => PadTemplateId::GameCube,
        "wiiu" | "3ds" => PadTemplateId::NintendoDualStick,
        "flash" => PadTemplateId::FlashTouch,
        "java" => PadTemplateId::JavaKeypad,
        _ => PadTemplateId::Classic2Btn,
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[cfg(test)]
pub fn is_3d_stick_template(id: PadTemplateId) -> bool {
    matches!(
        id,
        PadTemplateId::N64
            | PadTemplateId::DualMode3D
            | PadTemplateId::DualStickPs
            | PadTemplateId::GameCube
            | PadTemplateId::NintendoDualStick
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlGroup {
    LeftPrimary = 0,
    RightPrimary = 1,
    LeftShoulder = 2,
    RightShoulder = 3,
    CenterBar = 4,
    AuxCluster = 5,
}

impl ControlGroup {
    pub fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::LeftPrimary, true) => "Left D-Pad / Stick",
            (Self::LeftPrimary, false) => "左手主控区",
            (Self::RightPrimary, true) => "Right Face / Keypad",
            (Self::RightPrimary, false) => "右手功能键",
            (Self::LeftShoulder, true) => "Left Shoulders",
            (Self::LeftShoulder, false) => "左肩键组",
            (Self::RightShoulder, true) => "Right Shoulders",
            (Self::RightShoulder, false) => "右肩键组",
            (Self::CenterBar, true) => "Select / Start Bar",
            (Self::CenterBar, false) => "居中系统键",
            (Self::AuxCluster, true) => "Secondary Stick / Aux",
            (Self::AuxCluster, false) => "辅助摇杆/功能区",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Dpad,
    LeftStick,
    RightStick,
    PushButton,
    RightStickDir(i8, i8), // N64 C-buttons -> 右摇杆数字方向
    ActionToggle(u8),      // 1=Turbo, 2=SplitScreen, 3=FlashStripToggle, 4=SoftKeyboard, 5=PsvRearLatch
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlShape {
    Circle = 0,
    Pill = 1,
    CrossDpad = 2,
    JoystickRing = 3,
    OctagonStick = 4,
    KidneyBean = 5,
    PhoneKey = 6,
}

#[derive(Clone, Debug)]
pub struct ResolvedControl {
    #[allow(dead_code)]
    pub id: &'static str,
    pub kind: ControlKind,
    pub shape: ControlShape,
    pub group: u8,
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub bit: u16,
    pub keyboard_key: Option<&'static str>,
    pub label: &'static str,
    pub accent: [u8; 3],
    pub group_opacity: f32,
    pub is_latch: bool,
    pub turbo_capable: bool,
    pub octagon: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChordBridge {
    pub a_idx: usize,
    pub b_idx: usize,
    pub combo_bit: u16,
}

#[derive(Clone, Debug)]
pub struct SolveOpts {
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub inset_left: f32,
    pub inset_right: f32,
    pub inset_top: f32,
    pub inset_bottom: f32,
    /// 竖屏模式下屏幕及工具条占用的顶部下界；横屏下由安全区顶部决定。
    pub portrait_pad_top: f32,
    pub landscape: bool,
    pub size_index: u8,
    pub position_index: u8,
    pub claw_shoulders: bool,
    pub flash_collapsed: bool,
    pub custom_layout: CustomPadLayout,
}

impl Default for SolveOpts {
    fn default() -> Self {
        Self {
            canvas_w: 914.0,
            canvas_h: 411.0,
            inset_left: 18.0,
            inset_right: 18.0,
            inset_top: 14.0,
            inset_bottom: 14.0,
            portrait_pad_top: 380.0,
            landscape: true,
            size_index: 1,
            position_index: 0,
            claw_shoulders: false,
            flash_collapsed: false,
            custom_layout: CustomPadLayout::default(),
        }
    }
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct SolvedPadLayout {
    pub template: PadTemplateId,
    pub unit: f32,
    pub pad_top: f32,
    pub pad_bottom: f32,
    pub controls: Vec<ResolvedControl>,
    pub bridges: Vec<ChordBridge>,
}

#[allow(dead_code)]
impl SolvedPadLayout {
    pub fn exclusion_rects_px(&self, scale: f32) -> Vec<[i32; 4]> {
        let mut out = Vec::new();
        for c in &self.controls {
            if matches!(c.kind, ControlKind::Dpad | ControlKind::LeftStick | ControlKind::RightStick) {
                let x = ((c.cx - c.w * 0.55) * scale).floor() as i32;
                let y = ((c.cy - c.h * 0.55) * scale).floor() as i32;
                let w = ((c.w * 1.10) * scale).ceil() as i32;
                let h = ((c.h * 1.10) * scale).ceil() as i32;
                out.push([x, y, w, h]);
            }
        }
        out
    }
}

fn btn(
    id: &'static str,
    group: ControlGroup,
    cx: f32,
    cy: f32,
    size: f32,
    bit: u16,
    label: &'static str,
    accent: [u8; 3],
) -> ResolvedControl {
    ResolvedControl {
        id,
        kind: ControlKind::PushButton,
        shape: ControlShape::Circle,
        group: group as u8,
        cx,
        cy,
        w: size,
        h: size,
        bit,
        keyboard_key: None,
        label,
        accent,
        group_opacity: 1.0,
        is_latch: false,
        turbo_capable: false,
        octagon: false,
    }
}

fn pill(
    id: &'static str,
    group: ControlGroup,
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    bit: u16,
    label: &'static str,
    accent: [u8; 3],
) -> ResolvedControl {
    ResolvedControl {
        id,
        kind: ControlKind::PushButton,
        shape: ControlShape::Pill,
        group: group as u8,
        cx,
        cy,
        w,
        h,
        bit,
        keyboard_key: None,
        label,
        accent,
        group_opacity: 1.0,
        is_latch: false,
        turbo_capable: false,
        octagon: false,
    }
}

fn kb_btn(
    id: &'static str,
    group: ControlGroup,
    shape: ControlShape,
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    key: &'static str,
    label: &'static str,
    accent: [u8; 3],
) -> ResolvedControl {
    ResolvedControl {
        id,
        kind: ControlKind::PushButton,
        shape,
        group: group as u8,
        cx,
        cy,
        w,
        h,
        bit: 0,
        keyboard_key: Some(key),
        label,
        accent,
        group_opacity: 1.0,
        is_latch: false,
        turbo_capable: false,
        octagon: false,
    }
}

fn latch_pill(mut ctrl: ResolvedControl) -> ResolvedControl {
    ctrl.is_latch = true;
    ctrl
}

fn turbo_on(mut ctrl: ResolvedControl) -> ResolvedControl {
    ctrl.turbo_capable = true;
    ctrl
}

pub fn solve_layout(platform: &str, opts: &SolveOpts) -> SolvedPadLayout {
    let template = template_for_platform(platform);
    let w = opts.canvas_w.max(320.0);
    let h = opts.canvas_h.max(320.0);
    let landscape = opts.landscape && w > h;
    let size_idx = opts.size_index.min(2) as f32;
    let pos_idx = opts.position_index.min(2) as f32;

    let safe_l = if template == PadTemplateId::Classic2Btn && landscape {
        opts.inset_left.max(18.0)
    } else {
        opts.inset_left.max(14.0)
    };
    let safe_r = if template == PadTemplateId::Classic2Btn && landscape {
        opts.inset_right.max(18.0)
    } else {
        opts.inset_right.max(14.0)
    };
    let safe_t = opts.inset_top.max(10.0);
    let safe_b = opts.inset_bottom.max(14.0);
    let usable_w = (w - safe_l - safe_r).max(200.0);

    let pad_bottom = h - safe_b;
    let pad_top = if landscape {
        safe_t + 36.0
    } else {
        opts.portrait_pad_top.clamp(safe_t + 80.0, (pad_bottom - 140.0).max(safe_t + 80.0))
    };

    // 保留 NES Classic 横屏经过真机仪器测试校准的单位尺度，确保 2160x1080 兼容及最佳拇指跨度
    let u = if landscape && template == PadTemplateId::Classic2Btn {
        let top_e = safe_t.max(14.0);
        (44.0 + 6.0 * size_idx)
            .min(usable_w / 5.8)
            .min((h - safe_b - top_e - 110.0) / 3.0)
            .max(24.0)
    } else if landscape {
        let avail_h = (pad_bottom - safe_t - 40.0).max(160.0);
        (38.0 + 4.5 * size_idx)
            .min(usable_w / 12.6)
            .min(avail_h / 5.2)
            .max(24.0)
    } else {
        let avail_h = (pad_bottom - pad_top).max(150.0);
        (36.0 + 4.5 * size_idx)
            .min(usable_w / 8.2)
            .min(avail_h / 4.4)
            .max(23.0)
    };

    // 整体基准垂直锚位（Classic 保持底部 -54px 净空以容纳 Start/Select 与 2160x1080 测试坐标）
    let mut base_bottom = pad_bottom - 48.0 - pos_idx * if landscape { 14.0 } else { 10.0 };
    if landscape && template == PadTemplateId::Classic2Btn {
        let classic_top = (pad_bottom - 54.0 - 3.0 * u - pos_idx * 18.0).max(safe_t.max(14.0) + 52.0);
        base_bottom = classic_top + 3.0 * u;
    } else {
        let min_top = pad_top + if opts.claw_shoulders { 40.0 } else { 48.0 };
        base_bottom = base_bottom.max(min_top + 3.0 * u);
        if base_bottom > pad_bottom - 38.0 {
            base_bottom = pad_bottom - 38.0;
        }
    }

    let mut controls: Vec<ResolvedControl> = Vec::with_capacity(28);
    let mut bridges: Vec<ChordBridge> = Vec::new();

    let center_x = safe_l + usable_w * 0.5;
    let center_y = pad_bottom - 18.0;

    // 统一左/右主控中心基准
    let dpad_classic_cx = safe_l + 1.5 * u;
    let dpad_classic_cy = base_bottom - 1.5 * u;

    // 四指爪式 vs 拇指友好弧位肩键辅助放置器
    let push_shoulders = |controls: &mut Vec<ResolvedControl>,
                          has_l2: bool,
                          l1_bit: u16,
                          l2_bit: u16,
                          r1_bit: u16,
                          r2_bit: u16,
                          l1_lbl: &'static str,
                          l2_lbl: &'static str,
                          r1_lbl: &'static str,
                          r2_lbl: &'static str,
                          l_accent: [u8; 3],
                          r_accent: [u8; 3],
                          top_avoid_right: f32| {
        let pw = (1.18 * u).clamp(44.0, 68.0);
        let ph = if landscape { 28.0 } else { 26.0 };
        if opts.claw_shoulders && landscape {
            // 四指爪式：位于屏幕上沿左右顶角，右肩向左避让右上角极简暂停角标
            let sy = safe_t + 18.0;
            controls.push(pill("l1", ControlGroup::LeftShoulder, safe_l + pw * 0.5, sy, pw, ph, l1_bit, l1_lbl, l_accent));
            if has_l2 {
                controls.push(latch_pill(pill("l2", ControlGroup::LeftShoulder, safe_l + pw * 1.62 + 4.0, sy, pw, ph, l2_bit, l2_lbl, l_accent)));
            }
            let r_base = w - safe_r - top_avoid_right;
            controls.push(pill("r1", ControlGroup::RightShoulder, r_base - pw * 0.5, sy, pw, ph, r1_bit, r1_lbl, r_accent));
            if has_l2 {
                controls.push(latch_pill(pill("r2", ControlGroup::RightShoulder, r_base - pw * 1.62 - 4.0, sy, pw, ph, r2_bit, r2_lbl, r_accent)));
            }
        } else {
            // 拇指友好弧位：舒展置于主手区域上方且保留充足指腹间隔
            let sy = if landscape {
                (base_bottom - 3.78 * u).max(safe_t + 36.0)
            } else {
                pad_top + 16.0
            };
            controls.push(pill("l1", ControlGroup::LeftShoulder, safe_l + pw * 0.55, sy, pw, ph, l1_bit, l1_lbl, l_accent));
            if has_l2 {
                controls.push(latch_pill(pill("l2", ControlGroup::LeftShoulder, safe_l + pw * 1.68 + 4.0, sy, pw, ph, l2_bit, l2_lbl, l_accent)));
            }
            controls.push(pill("r1", ControlGroup::RightShoulder, w - safe_r - pw * 0.55, sy, pw, ph, r1_bit, r1_lbl, r_accent));
            if has_l2 {
                controls.push(latch_pill(pill("r2", ControlGroup::RightShoulder, w - safe_r - pw * 1.68 - 4.0, sy, pw, ph, r2_bit, r2_lbl, r_accent)));
            }
        }
    };

    match template {
        PadTemplateId::Classic2Btn => {
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: dpad_classic_cy,
                w: 3.0 * u,
                h: 3.0 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            let (b_lbl, a_lbl, has_sel, sys_lbl) = match platform {
                "sms" | "gg" => ("1", "2", false, "PAUSE"),
                "gb" => ("B", "A", true, "START"),
                "ngp" => ("A", "B", false, "OPT"),
                _ => ("B", "A", true, "START"),
            };
            let b_cx = w - safe_r - 2.05 * u;
            let b_cy = (base_bottom - 3.0 * u) + 1.9 * u;
            let a_cx = w - safe_r - 0.65 * u;
            let a_cy = (base_bottom - 3.0 * u) + 1.1 * u;
            let b_sz = (1.16 * u).clamp(44.0, 62.0);
            let b_idx = controls.len();
            controls.push(turbo_on(btn("btn_b", ControlGroup::RightPrimary, b_cx, b_cy, b_sz, BIT_B, b_lbl, [244, 63, 94])));
            let a_idx = controls.len();
            controls.push(turbo_on(btn("btn_a", ControlGroup::RightPrimary, a_cx, a_cy, b_sz, BIT_A, a_lbl, [244, 63, 94])));
            bridges.push(ChordBridge { a_idx, b_idx, combo_bit: BIT_B | BIT_A });

            if has_sel {
                controls.push(pill("select", ControlGroup::CenterBar, center_x - 45.0, center_y, 76.0, 26.0, BIT_SELECT, "SELECT", [148, 163, 184]));
                controls.push(pill("start", ControlGroup::CenterBar, center_x + 45.0, center_y, 76.0, 26.0, BIT_START, sys_lbl, [148, 163, 184]));
            } else {
                controls.push(pill("start", ControlGroup::CenterBar, center_x, center_y, 82.0, 26.0, BIT_START, sys_lbl, [148, 163, 184]));
            }
            if usable_w >= 460.0 {
                let tx = if has_sel { center_x - 118.0 } else { center_x - 86.0 };
                controls.push(ResolvedControl {
                    id: "turbo_toggle",
                    kind: ControlKind::ActionToggle(1),
                    shape: ControlShape::Pill,
                    group: ControlGroup::CenterBar as u8,
                    cx: tx,
                    cy: center_y,
                    w: 58.0,
                    h: 24.0,
                    bit: 0,
                    keyboard_key: None,
                    label: "TURBO",
                        accent: [251, 191, 36],
                    group_opacity: 1.0,
                    is_latch: true,
                    turbo_capable: false,
                    octagon: false,
                });
            }
        }
        PadTemplateId::AtariSingle => {
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: dpad_classic_cy,
                w: 3.0 * u,
                h: 3.0 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [249, 115, 22],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: true,
            });
            let fire_sz = (1.55 * u).clamp(58.0, 80.0);
            controls.push(turbo_on(btn(
                "btn_b",
                ControlGroup::RightPrimary,
                w - safe_r - 1.28 * u,
                base_bottom - 1.45 * u,
                fire_sz,
                BIT_B,
                "FIRE",
                [249, 115, 22],
            )));
            controls.push(pill("select", ControlGroup::CenterBar, center_x - 44.0, center_y, 72.0, 26.0, BIT_SELECT, "SELECT", [148, 163, 184]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x + 44.0, center_y, 72.0, 26.0, BIT_START, "RESET", [249, 115, 22]));
        }
        PadTemplateId::GbaShoulder => {
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: dpad_classic_cy,
                w: 2.9 * u,
                h: 2.9 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [167, 139, 250],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            push_shoulders(&mut controls, false, BIT_L, 0, BIT_R, 0, "L", "", "R", "", [167, 139, 250], [167, 139, 250], 72.0);
            let b_sz = (1.22 * u).clamp(46.0, 64.0);
            let b_idx = controls.len();
            controls.push(turbo_on(btn("btn_b", ControlGroup::RightPrimary, w - safe_r - 2.05 * u, base_bottom - 1.10 * u, b_sz, BIT_B, "B", [192, 132, 252])));
            let a_idx = controls.len();
            controls.push(turbo_on(btn("btn_a", ControlGroup::RightPrimary, w - safe_r - 0.65 * u, base_bottom - 1.85 * u, b_sz, BIT_A, "A", [192, 132, 252])));
            bridges.push(ChordBridge { a_idx, b_idx, combo_bit: BIT_B | BIT_A });
            controls.push(pill("select", ControlGroup::CenterBar, center_x - 45.0, center_y, 76.0, 26.0, BIT_SELECT, "SELECT", [148, 163, 184]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x + 45.0, center_y, 76.0, 26.0, BIT_START, "START", [148, 163, 184]));
        }
        PadTemplateId::SnesDiamond => {
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: dpad_classic_cy,
                w: 2.9 * u,
                h: 2.9 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            push_shoulders(&mut controls, false, BIT_L, 0, BIT_R, 0, "L", "", "R", "", [148, 163, 184], [148, 163, 184], 72.0);
            let fc_x = w - safe_r - 1.42 * u;
            let fc_y = base_bottom - 1.50 * u;
            let r = 0.84 * u;
            let fsz = (0.96 * u).clamp(38.0, 50.0);
            let x_idx = controls.len();
            controls.push(turbo_on(btn("btn_x", ControlGroup::RightPrimary, fc_x, fc_y - r, fsz, BIT_X, "X", [59, 130, 246])));
            let y_idx = controls.len();
            controls.push(turbo_on(btn("btn_y", ControlGroup::RightPrimary, fc_x - r, fc_y, fsz, BIT_Y, "Y", [34, 197, 94])));
            let a_idx = controls.len();
            controls.push(turbo_on(btn("btn_a", ControlGroup::RightPrimary, fc_x + r, fc_y, fsz, BIT_A, "A", [239, 68, 68])));
            let b_idx = controls.len();
            controls.push(turbo_on(btn("btn_b", ControlGroup::RightPrimary, fc_x, fc_y + r, fsz, BIT_B, "B", [234, 179, 8])));
            bridges.push(ChordBridge { a_idx: y_idx, b_idx, combo_bit: BIT_Y | BIT_B });
            bridges.push(ChordBridge { a_idx: b_idx, b_idx: a_idx, combo_bit: BIT_B | BIT_A });
            bridges.push(ChordBridge { a_idx: x_idx, b_idx: a_idx, combo_bit: BIT_X | BIT_A });
            controls.push(pill("select", ControlGroup::CenterBar, center_x - 45.0, center_y, 76.0, 26.0, BIT_SELECT, "SELECT", [148, 163, 184]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x + 45.0, center_y, 76.0, 26.0, BIT_START, "START", [148, 163, 184]));
        }
        PadTemplateId::Sega6Btn => {
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: dpad_classic_cy,
                w: 2.9 * u,
                h: 2.9 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [96, 165, 250],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            let is_saturn = platform == "saturn";
            if is_saturn {
                push_shoulders(&mut controls, false, BIT_L2, 0, BIT_R2, 0, "L", "", "R", "", [96, 165, 250], [96, 165, 250], 72.0);
            }
            // 弧形两排六键：间距 >= 0.96*u 保证零重叠且连续拇指连招
            let step = (1.10 * u).clamp(42.0, 54.0);
            let small = (0.84 * u).clamp(34.0, 42.0);
            let big = (0.94 * u).clamp(38.0, 46.0);
            let gx = w - safe_r - 1.62 * u;
            let gy = base_bottom - 1.38 * u;
            let (top_bits, bot_bits) = if is_saturn {
                ([(BIT_Y, "X"), (BIT_X, "Y"), (BIT_L, "Z")], [(BIT_B, "A"), (BIT_A, "B"), (BIT_R, "C")])
            } else {
                ([(BIT_L, "X"), (BIT_X, "Y"), (BIT_R, "Z")], [(BIT_Y, "A"), (BIT_B, "B"), (BIT_A, "C")])
            };
            let t0 = controls.len();
            controls.push(btn("btn_x", ControlGroup::RightPrimary, gx - step, gy - step * 0.56, small, top_bits[0].0, top_bits[0].1, [148, 163, 184]));
            let t1 = controls.len();
            controls.push(btn("btn_y", ControlGroup::RightPrimary, gx, gy - step * 0.72, small, top_bits[1].0, top_bits[1].1, [148, 163, 184]));
            controls.push(btn("btn_z", ControlGroup::RightPrimary, gx + step, gy - step * 0.56, small, top_bits[2].0, top_bits[2].1, [148, 163, 184]));
            let b0 = controls.len();
            controls.push(btn("btn_a", ControlGroup::RightPrimary, gx - step, gy + step * 0.52, big, bot_bits[0].0, bot_bits[0].1, [59, 130, 246]));
            let b1 = controls.len();
            controls.push(btn("btn_b", ControlGroup::RightPrimary, gx, gy + step * 0.36, big, bot_bits[1].0, bot_bits[1].1, [59, 130, 246]));
            let b2 = controls.len();
            controls.push(btn("btn_c", ControlGroup::RightPrimary, gx + step, gy + step * 0.52, big, bot_bits[2].0, bot_bits[2].1, [59, 130, 246]));
            bridges.push(ChordBridge { a_idx: b0, b_idx: b1, combo_bit: bot_bits[0].0 | bot_bits[1].0 });
            bridges.push(ChordBridge { a_idx: b1, b_idx: b2, combo_bit: bot_bits[1].0 | bot_bits[2].0 });
            bridges.push(ChordBridge { a_idx: t0, b_idx: b0, combo_bit: top_bits[0].0 | bot_bits[0].0 });
            bridges.push(ChordBridge { a_idx: t1, b_idx: b1, combo_bit: top_bits[1].0 | bot_bits[1].0 });

            if !is_saturn {
                controls.push(pill("mode", ControlGroup::CenterBar, center_x - 45.0, center_y, 70.0, 26.0, BIT_SELECT, "MODE", [148, 163, 184]));
                controls.push(pill("start", ControlGroup::CenterBar, center_x + 45.0, center_y, 74.0, 26.0, BIT_START, "START", [96, 165, 250]));
            } else {
                controls.push(pill("start", ControlGroup::CenterBar, center_x, center_y, 82.0, 26.0, BIT_START, "START", [96, 165, 250]));
            }
        }
        PadTemplateId::Nec6Btn => {
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: dpad_classic_cy,
                w: 2.9 * u,
                h: 2.9 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [251, 146, 60],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            let step = (1.10 * u).clamp(42.0, 52.0);
            let small = (0.82 * u).clamp(32.0, 40.0);
            let big = (0.96 * u).clamp(38.0, 46.0);
            let gx = w - safe_r - 1.64 * u;
            let gy = base_bottom - 1.38 * u;
            if platform == "pcfx" {
                controls.push(btn("btn_iv", ControlGroup::RightPrimary, gx - step, gy - step * 0.56, small, BIT_Y, "IV", [148, 163, 184]));
                controls.push(btn("btn_v", ControlGroup::RightPrimary, gx, gy - step * 0.68, small, BIT_L, "V", [148, 163, 184]));
                controls.push(btn("btn_vi", ControlGroup::RightPrimary, gx + step, gy - step * 0.56, small, BIT_R, "VI", [148, 163, 184]));
                controls.push(btn("btn_iii", ControlGroup::RightPrimary, gx - step, gy + step * 0.52, small, BIT_X, "III", [251, 146, 60]));
                controls.push(btn("btn_ii", ControlGroup::RightPrimary, gx, gy + step * 0.36, big, BIT_B, "II", [251, 146, 60]));
                controls.push(btn("btn_i", ControlGroup::RightPrimary, gx + step, gy + step * 0.52, big, BIT_A, "I", [251, 146, 60]));
            } else {
                // PCE: II(BIT_B) 与 I(BIT_A) 为大主拍键 + 上排 III~VI 扩展四键
                controls.push(btn("btn_iii", ControlGroup::RightPrimary, gx - step * 1.10, gy - step * 0.72, small, BIT_Y, "III", [148, 163, 184]));
                controls.push(btn("btn_iv", ControlGroup::RightPrimary, gx - step * 0.14, gy - step * 0.78, small, BIT_X, "IV", [148, 163, 184]));
                controls.push(btn("btn_v", ControlGroup::RightPrimary, gx + step * 0.80, gy - step * 0.72, small, BIT_L, "V", [148, 163, 184]));
                controls.push(btn("btn_vi", ControlGroup::RightPrimary, gx + step * 0.96, gy + step * 0.24, small, BIT_R, "VI", [148, 163, 184]));
                let ii_idx = controls.len();
                controls.push(turbo_on(btn("btn_ii", ControlGroup::RightPrimary, gx - step * 0.88, gy + step * 0.48, big, BIT_B, "II", [244, 63, 94])));
                let i_idx = controls.len();
                controls.push(turbo_on(btn("btn_i", ControlGroup::RightPrimary, gx + step * 0.08, gy + step * 0.38, big, BIT_A, "I", [244, 63, 94])));
                bridges.push(ChordBridge { a_idx: ii_idx, b_idx: i_idx, combo_bit: BIT_B | BIT_A });
            }
            controls.push(pill("select", ControlGroup::CenterBar, center_x - 45.0, center_y, 74.0, 26.0, BIT_SELECT, "SELECT", [148, 163, 184]));
            controls.push(pill("run", ControlGroup::CenterBar, center_x + 45.0, center_y, 74.0, 26.0, BIT_START, "RUN", [251, 146, 60]));
        }
        PadTemplateId::WonderSwan => {
            // Left X-cursor
            let ws_x_cy = if landscape { dpad_classic_cy } else { base_bottom - 1.42 * u };
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: ws_x_cy,
                w: 2.75 * u,
                h: 2.75 * u,
                bit: 0,
                keyboard_key: None,
                label: "X",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            // 上方 Y1..Y4 菱形四向键 (8192/2048/4096/1024) 独立于右下方 A/B，彻底无重叠
            let yx = if landscape { safe_l + 4.10 * u } else { w - safe_r - 1.25 * u };
            let yy = if landscape { (base_bottom - 2.55 * u).max(safe_t + 0.95 * u) } else { pad_top + 1.05 * u };
            let yr = 0.62 * u;
            let ysz = (0.72 * u).clamp(28.0, 38.0);
            controls.push(btn("ws_y1", ControlGroup::AuxCluster, yx, yy - yr, ysz, BIT_R2, "Y1", [56, 189, 248]));
            controls.push(btn("ws_y2", ControlGroup::AuxCluster, yx + yr, yy, ysz, BIT_R, "Y2", [56, 189, 248]));
            controls.push(btn("ws_y3", ControlGroup::AuxCluster, yx, yy + yr, ysz, BIT_L2, "Y3", [56, 189, 248]));
            controls.push(btn("ws_y4", ControlGroup::AuxCluster, yx - yr, yy, ysz, BIT_L, "Y4", [56, 189, 248]));

            let b_sz = (1.10 * u).clamp(44.0, 58.0);
            controls.push(btn("btn_b", ControlGroup::RightPrimary, w - safe_r - 1.95 * u, base_bottom - 0.95 * u, b_sz, BIT_B, "B", [52, 211, 153]));
            controls.push(btn("btn_a", ControlGroup::RightPrimary, w - safe_r - 0.65 * u, base_bottom - 1.65 * u, b_sz, BIT_A, "A", [52, 211, 153]));
            controls.push(pill("select", ControlGroup::CenterBar, center_x - 45.0, center_y, 74.0, 26.0, BIT_SELECT, "ROT", [148, 163, 184]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x + 45.0, center_y, 74.0, 26.0, BIT_START, "START", [52, 211, 153]));
        }
        PadTemplateId::Arcade6Btn => {
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::LeftPrimary as u8,
                cx: dpad_classic_cx,
                cy: dpad_classic_cy,
                w: 3.0 * u,
                h: 3.0 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [251, 191, 36],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: true,
            });
            let step = (1.12 * u).clamp(42.0, 54.0);
            let ksz = (0.92 * u).clamp(38.0, 46.0);
            let gx = w - safe_r - 1.66 * u;
            let gy = base_bottom - 1.45 * u;
            let lp = controls.len();
            controls.push(turbo_on(btn("lp", ControlGroup::RightPrimary, gx - step, gy - step * 0.56, ksz, BIT_Y, "LP", [59, 130, 246])));
            let mp = controls.len();
            controls.push(turbo_on(btn("mp", ControlGroup::RightPrimary, gx, gy - step * 0.66, ksz, BIT_X, "MP", [251, 191, 36])));
            let hp = controls.len();
            controls.push(turbo_on(btn("hp", ControlGroup::RightPrimary, gx + step, gy - step * 0.56, ksz, BIT_L, "HP", [239, 68, 68])));
            let lk = controls.len();
            controls.push(turbo_on(btn("lk", ControlGroup::RightPrimary, gx - step, gy + step * 0.56, ksz, BIT_B, "LK", [59, 130, 246])));
            let mk = controls.len();
            controls.push(turbo_on(btn("mk", ControlGroup::RightPrimary, gx, gy + step * 0.46, ksz, BIT_A, "MK", [251, 191, 36])));
            let hk = controls.len();
            controls.push(turbo_on(btn("hk", ControlGroup::RightPrimary, gx + step, gy + step * 0.56, ksz, BIT_R, "HK", [239, 68, 68])));
            bridges.push(ChordBridge { a_idx: lp, b_idx: lk, combo_bit: BIT_Y | BIT_B });
            bridges.push(ChordBridge { a_idx: mp, b_idx: mk, combo_bit: BIT_X | BIT_A });
            bridges.push(ChordBridge { a_idx: hp, b_idx: hk, combo_bit: BIT_L | BIT_R });
            bridges.push(ChordBridge { a_idx: lp, b_idx: mp, combo_bit: BIT_Y | BIT_X });
            bridges.push(ChordBridge { a_idx: lk, b_idx: mk, combo_bit: BIT_B | BIT_A });
            controls.push(pill("coin", ControlGroup::CenterBar, center_x - 45.0, center_y, 74.0, 26.0, BIT_SELECT, "COIN", [251, 191, 36]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x + 45.0, center_y, 74.0, 26.0, BIT_START, "START", [239, 68, 68]));
        }
        PadTemplateId::N64 => {
            // 同时显示：八角摇杆 (主上方) + D-Pad (副下内)
            let stick_cx = safe_l + 0.96 * u;
            let stick_cy = base_bottom - 2.08 * u;
            let dpad_cx = safe_l + 2.48 * u;
            let dpad_cy = base_bottom - 0.68 * u;
            controls.push(ResolvedControl {
                id: "lstick",
                kind: ControlKind::LeftStick,
                shape: ControlShape::OctagonStick,
                group: ControlGroup::LeftPrimary as u8,
                cx: stick_cx,
                cy: stick_cy,
                w: 1.82 * u,
                h: 1.82 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: true,
            });
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::AuxCluster as u8,
                cx: dpad_cx,
                cy: dpad_cy,
                w: 1.56 * u,
                h: 1.56 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            push_shoulders(&mut controls, true, BIT_L, BIT_L2, BIT_R, 0, "L", "Z", "R", "", [148, 163, 184], [148, 163, 184], 72.0);
            // 去掉多余的 R2（push_shoulders has_l2 生成了 L2，N64 右侧只需要 R，弹出占位或单独构造）
            controls.pop();
            // 4 个黄色 C 键菱形在右上
            let cx = w - safe_r - 1.38 * u;
            let cy = base_bottom - 2.40 * u;
            let cr = 0.56 * u;
            let csz = (0.68 * u).clamp(26.0, 35.0);
            for (cid, ox, oy, dx, dy, lbl) in [
                ("c_up", 0.0, -cr, 0, -1, "C▲"),
                ("c_down", 0.0, cr, 0, 1, "C▼"),
                ("c_left", -cr, 0.0, -1, 0, "C◀"),
                ("c_right", cr, 0.0, 1, 0, "C▶"),
            ] {
                controls.push(ResolvedControl {
                    id: cid,
                    kind: ControlKind::RightStickDir(dx, dy),
                    shape: ControlShape::Circle,
                    group: ControlGroup::RightPrimary as u8,
                    cx: cx + ox,
                    cy: cy + oy,
                    w: csz,
                    h: csz,
                    bit: 0,
                    keyboard_key: None,
                    label: lbl,
                        accent: [250, 204, 21],
                    group_opacity: 1.0,
                    is_latch: false,
                    turbo_capable: false,
                    octagon: false,
                });
            }
            let absz = (1.02 * u).clamp(40.0, 50.0);
            controls.push(btn("btn_b", ControlGroup::RightPrimary, w - safe_r - 2.02 * u, base_bottom - 0.72 * u, absz, BIT_Y, "B", [34, 197, 94]));
            controls.push(btn("btn_a", ControlGroup::RightPrimary, w - safe_r - 0.72 * u, base_bottom - 0.90 * u, absz * 1.06, BIT_B, "A", [59, 130, 246]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x, center_y, 76.0, 26.0, BIT_START, "START", [239, 68, 68]));
        }
        PadTemplateId::DualMode3D => {
            // PS1 / PSP / Dreamcast: 横/竖屏均同显 L-Stick 与 D-Pad
            controls.push(ResolvedControl {
                id: "lstick",
                kind: ControlKind::LeftStick,
                shape: ControlShape::JoystickRing,
                group: ControlGroup::LeftPrimary as u8,
                cx: safe_l + 0.96 * u,
                cy: base_bottom - 2.08 * u,
                w: 1.80 * u,
                h: 1.80 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [96, 165, 250],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::AuxCluster as u8,
                cx: safe_l + 2.48 * u,
                cy: base_bottom - 0.68 * u,
                w: 1.56 * u,
                h: 1.56 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            match platform {
                "ps1" => {
                    push_shoulders(&mut controls, true, BIT_L, BIT_L2, BIT_R, BIT_R2, "L1", "L2", "R1", "R2", [148, 163, 184], [148, 163, 184], 72.0);
                }
                "dreamcast" => {
                    push_shoulders(&mut controls, false, BIT_L2, 0, BIT_R2, 0, "L", "", "R", "", [251, 146, 60], [251, 146, 60], 72.0);
                }
                _ => {
                    push_shoulders(&mut controls, false, BIT_L, 0, BIT_R, 0, "L", "", "R", "", [148, 163, 184], [148, 163, 184], 72.0);
                }
            }
            let fc_x = w - safe_r - 1.38 * u;
            let fc_y = base_bottom - 1.48 * u;
            let r = 0.80 * u;
            let fsz = (0.98 * u).clamp(38.0, 52.0);
            let is_dc = platform == "dreamcast";
            let (ln, lw, le, ls) = if is_dc {
                ("Y", "X", "B", "A")
            } else {
                ("△", "□", "○", "×")
            };
            let (cn, cw, ce, cs) = if is_dc {
                ([250, 204, 21], [59, 130, 246], [239, 68, 68], [34, 197, 94])
            } else {
                ([45, 212, 191], [244, 114, 182], [251, 113, 133], [96, 165, 250])
            };
            controls.push(btn("btn_x", ControlGroup::RightPrimary, fc_x, fc_y - r, fsz, BIT_X, ln, cn));
            let y_idx = controls.len();
            controls.push(btn("btn_y", ControlGroup::RightPrimary, fc_x - r, fc_y, fsz, BIT_Y, lw, cw));
            let a_idx = controls.len();
            controls.push(btn("btn_a", ControlGroup::RightPrimary, fc_x + r, fc_y, fsz, BIT_A, le, ce));
            let b_idx = controls.len();
            controls.push(btn("btn_b", ControlGroup::RightPrimary, fc_x, fc_y + r, fsz, BIT_B, ls, cs));
            bridges.push(ChordBridge { a_idx: y_idx, b_idx, combo_bit: BIT_Y | BIT_B });
            bridges.push(ChordBridge { a_idx: b_idx, b_idx: a_idx, combo_bit: BIT_B | BIT_A });
            if !is_dc {
                controls.push(pill("select", ControlGroup::CenterBar, center_x - 45.0, center_y, 74.0, 26.0, BIT_SELECT, "SELECT", [148, 163, 184]));
                controls.push(pill("start", ControlGroup::CenterBar, center_x + 45.0, center_y, 74.0, 26.0, BIT_START, "START", [148, 163, 184]));
            } else {
                controls.push(pill("start", ControlGroup::CenterBar, center_x, center_y, 82.0, 26.0, BIT_START, "START", [251, 146, 60]));
            }
        }
        PadTemplateId::DualStickPs => {
            controls.push(ResolvedControl {
                id: "lstick",
                kind: ControlKind::LeftStick,
                shape: ControlShape::JoystickRing,
                group: ControlGroup::LeftPrimary as u8,
                cx: safe_l + 0.96 * u,
                cy: base_bottom - 2.10 * u,
                w: 1.76 * u,
                h: 1.76 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [96, 165, 250],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::AuxCluster as u8,
                cx: safe_l + 2.48 * u,
                cy: base_bottom - 0.68 * u,
                w: 1.50 * u,
                h: 1.50 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(ResolvedControl {
                id: "rstick",
                kind: ControlKind::RightStick,
                shape: ControlShape::JoystickRing,
                group: ControlGroup::AuxCluster as u8,
                cx: w - safe_r - 2.52 * u,
                cy: base_bottom - 0.68 * u,
                w: 1.66 * u,
                h: 1.66 * u,
                bit: 0,
                keyboard_key: None,
                label: "R",
                accent: [96, 165, 250],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            push_shoulders(&mut controls, true, BIT_L, BIT_L2, BIT_R, BIT_R2, "L1", "L2", "R1", "R2", [96, 165, 250], [96, 165, 250], 72.0);
            let fc_x = w - safe_r - 1.12 * u;
            let fc_y = base_bottom - 2.22 * u;
            let r = 0.72 * u;
            let fsz = (0.88 * u).clamp(34.0, 46.0);
            controls.push(btn("btn_x", ControlGroup::RightPrimary, fc_x, fc_y - r, fsz, BIT_X, "△", [45, 212, 191]));
            let y_idx = controls.len();
            controls.push(btn("btn_y", ControlGroup::RightPrimary, fc_x - r, fc_y, fsz, BIT_Y, "□", [244, 114, 182]));
            let a_idx = controls.len();
            controls.push(btn("btn_a", ControlGroup::RightPrimary, fc_x + r, fc_y, fsz, BIT_A, "○", [251, 113, 133]));
            let b_idx = controls.len();
            controls.push(btn("btn_b", ControlGroup::RightPrimary, fc_x, fc_y + r, fsz, BIT_B, "×", [96, 165, 250]));
            bridges.push(ChordBridge { a_idx: y_idx, b_idx, combo_bit: BIT_Y | BIT_B });
            bridges.push(ChordBridge { a_idx: b_idx, b_idx: a_idx, combo_bit: BIT_B | BIT_A });
            controls.push(pill("select", ControlGroup::CenterBar, center_x - 42.0, center_y, 68.0, 24.0, BIT_SELECT, "SEL", [148, 163, 184]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x + 42.0, center_y, 68.0, 24.0, BIT_START, "STA", [148, 163, 184]));
            if usable_w >= 460.0 {
                controls.push(pill("l3", ControlGroup::CenterBar, center_x - 104.0, center_y, 44.0, 24.0, BIT_L3, "L3", [96, 165, 250]));
                controls.push(pill("r3", ControlGroup::CenterBar, center_x + 104.0, center_y, 44.0, 24.0, BIT_R3, "R3", [96, 165, 250]));
            }
            if platform == "psv" && usable_w >= 540.0 {
                controls.push(ResolvedControl {
                    id: "psv_rear",
                    kind: ControlKind::ActionToggle(5),
                    shape: ControlShape::Pill,
                    group: ControlGroup::CenterBar as u8,
                    cx: center_x,
                    cy: pad_bottom - 44.0,
                    w: 84.0,
                    h: 22.0,
                    bit: 0,
                    keyboard_key: None,
                    label: "REAR L2",
                        accent: [56, 189, 248],
                    group_opacity: 1.0,
                    is_latch: true,
                    turbo_capable: false,
                    octagon: false,
                });
            }
        }
        PadTemplateId::GameCube => {
            controls.push(ResolvedControl {
                id: "lstick",
                kind: ControlKind::LeftStick,
                shape: ControlShape::OctagonStick,
                group: ControlGroup::LeftPrimary as u8,
                cx: safe_l + 0.96 * u,
                cy: base_bottom - 2.10 * u,
                w: 1.78 * u,
                h: 1.78 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [167, 139, 250],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: true,
            });
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::AuxCluster as u8,
                cx: safe_l + 2.48 * u,
                cy: base_bottom - 0.68 * u,
                w: 1.48 * u,
                h: 1.48 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            // Dolphin Libretro 已验证：L=BIT_L2(4096), R=BIT_R2(8192), 紫 Z=BIT_R(2048)
            push_shoulders(&mut controls, false, BIT_L2, 0, BIT_R2, 0, "L", "", "R", "", [148, 163, 184], [148, 163, 184], 72.0);
            let z_y = if opts.claw_shoulders && landscape { safe_t + 18.0 } else { (base_bottom - 3.78 * u).max(safe_t + 36.0) };
            let z_x = if opts.claw_shoulders && landscape { w - safe_r - 72.0 - (1.18 * u).clamp(44.0, 68.0) * 1.62 - 4.0 } else { w - safe_r - (1.18 * u).clamp(44.0, 68.0) * 1.68 - 4.0 };
            controls.push(latch_pill(pill("btn_z", ControlGroup::RightShoulder, z_x, z_y, (1.10 * u).clamp(42.0, 60.0), if landscape { 28.0 } else { 26.0 }, BIT_R, "Z", [139, 92, 246])));

            // 标志性 GameCube 右手：大绿 A (256) + 小红 B (1) + 腰果 Y (2) & X (512) + 黄 C-Stick
            let acx = w - safe_r - 1.30 * u;
            let acy = base_bottom - 2.26 * u;
            controls.push(btn("btn_a", ControlGroup::RightPrimary, acx, acy, (1.08 * u).clamp(40.0, 52.0), BIT_A, "A", [34, 197, 94]));
            controls.push(btn("btn_b", ControlGroup::RightPrimary, acx - 0.84 * u, acy + 0.44 * u, (0.72 * u).clamp(28.0, 36.0), BIT_B, "B", [239, 68, 68]));
            controls.push(ResolvedControl {
                id: "btn_y",
                kind: ControlKind::PushButton,
                shape: ControlShape::KidneyBean,
                group: ControlGroup::RightPrimary as u8,
                cx: acx - 0.14 * u,
                cy: acy - 0.94 * u,
                w: (0.94 * u).clamp(36.0, 46.0),
                h: (0.52 * u).clamp(22.0, 28.0),
                bit: BIT_Y,
                keyboard_key: None,
                label: "Y",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(ResolvedControl {
                id: "btn_x",
                kind: ControlKind::PushButton,
                shape: ControlShape::KidneyBean,
                group: ControlGroup::RightPrimary as u8,
                cx: acx + 0.94 * u,
                cy: acy - 0.12 * u,
                w: (0.52 * u).clamp(22.0, 28.0),
                h: (0.94 * u).clamp(36.0, 46.0),
                bit: BIT_X,
                keyboard_key: None,
                label: "X",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(ResolvedControl {
                id: "cstick",
                kind: ControlKind::RightStick,
                shape: ControlShape::JoystickRing,
                group: ControlGroup::AuxCluster as u8,
                cx: w - safe_r - 2.68 * u,
                cy: base_bottom - 0.62 * u,
                w: 1.48 * u,
                h: 1.48 * u,
                bit: 0,
                keyboard_key: None,
                label: "C",
                accent: [250, 204, 21],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(pill("start", ControlGroup::CenterBar, center_x, center_y, 76.0, 26.0, BIT_START, "START", [148, 163, 184]));
        }
        PadTemplateId::NintendoDualStick => {
            let is_3ds = platform == "3ds";
            controls.push(ResolvedControl {
                id: "lstick",
                kind: ControlKind::LeftStick,
                shape: ControlShape::JoystickRing,
                group: ControlGroup::LeftPrimary as u8,
                cx: safe_l + 0.96 * u,
                cy: base_bottom - 2.10 * u,
                w: 1.76 * u,
                h: 1.76 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [56, 189, 248],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(ResolvedControl {
                id: "dpad",
                kind: ControlKind::Dpad,
                shape: ControlShape::CrossDpad,
                group: ControlGroup::AuxCluster as u8,
                cx: safe_l + 2.48 * u,
                cy: base_bottom - 0.68 * u,
                w: 1.50 * u,
                h: 1.50 * u,
                bit: 0,
                keyboard_key: None,
                label: "",
                accent: [148, 163, 184],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            controls.push(ResolvedControl {
                id: "rstick",
                kind: ControlKind::RightStick,
                shape: ControlShape::JoystickRing,
                group: ControlGroup::AuxCluster as u8,
                cx: w - safe_r - 2.52 * u,
                cy: base_bottom - 0.68 * u,
                w: if is_3ds { 1.48 * u } else { 1.66 * u },
                h: if is_3ds { 1.48 * u } else { 1.66 * u },
                bit: 0,
                keyboard_key: None,
                label: if is_3ds { "C" } else { "R" },
                accent: [56, 189, 248],
                group_opacity: 1.0,
                is_latch: false,
                turbo_capable: false,
                octagon: false,
            });
            push_shoulders(&mut controls, true, BIT_L, BIT_L2, BIT_R, BIT_R2, "L", "ZL", "R", "ZR", [56, 189, 248], [56, 189, 248], 72.0);
            let fc_x = w - safe_r - 1.12 * u;
            let fc_y = base_bottom - 2.22 * u;
            let r = 0.72 * u;
            let fsz = (0.88 * u).clamp(34.0, 46.0);
            controls.push(btn("btn_x", ControlGroup::RightPrimary, fc_x, fc_y - r, fsz, BIT_X, "X", [96, 165, 250]));
            let y_idx = controls.len();
            controls.push(btn("btn_y", ControlGroup::RightPrimary, fc_x - r, fc_y, fsz, BIT_Y, "Y", [52, 211, 153]));
            let a_idx = controls.len();
            controls.push(btn("btn_a", ControlGroup::RightPrimary, fc_x + r, fc_y, fsz, BIT_A, "A", [251, 113, 133]));
            let b_idx = controls.len();
            controls.push(btn("btn_b", ControlGroup::RightPrimary, fc_x, fc_y + r, fsz, BIT_B, "B", [250, 204, 21]));
            bridges.push(ChordBridge { a_idx: y_idx, b_idx, combo_bit: BIT_Y | BIT_B });
            bridges.push(ChordBridge { a_idx: b_idx, b_idx: a_idx, combo_bit: BIT_B | BIT_A });
            controls.push(pill("select", ControlGroup::CenterBar, center_x - 42.0, center_y, 68.0, 24.0, BIT_SELECT, if is_3ds { "SEL" } else { "−" }, [148, 163, 184]));
            controls.push(pill("start", ControlGroup::CenterBar, center_x + 42.0, center_y, 68.0, 24.0, BIT_START, if is_3ds { "STA" } else { "+" }, [148, 163, 184]));
        }
        PadTemplateId::FlashTouch => {
            // 默认极简悬浮底条，中间 >85% 画布留空给 Flash 原生触控鼠标点击
            if opts.flash_collapsed {
                controls.push(ResolvedControl {
                    id: "flash_expand",
                    kind: ControlKind::ActionToggle(3),
                    shape: ControlShape::Pill,
                    group: ControlGroup::AuxCluster as u8,
                    cx: w - safe_r - 44.0,
                    cy: center_y,
                    w: 82.0,
                    h: 28.0,
                    bit: 0,
                    keyboard_key: None,
                    label: "Keys ▲",
                        accent: [244, 114, 182],
                    group_opacity: 1.0,
                    is_latch: false,
                    turbo_capable: false,
                    octagon: false,
                });
            } else {
                // 紧凑左向四方 + 右侧 Flash 常用键位条 + 软键盘唤起 + 收起按钮
                let ax = safe_l + 1.08 * u;
                let ay = pad_bottom - 1.15 * u;
                let step = (0.76 * u).clamp(32.0, 42.0);
                let ksz = (0.74 * u).clamp(30.0, 40.0);
                controls.push(kb_btn("fl_up", ControlGroup::LeftPrimary, ControlShape::Circle, ax, ay - step, ksz, ksz, "up", "▲", [148, 163, 184]));
                controls.push(kb_btn("fl_down", ControlGroup::LeftPrimary, ControlShape::Circle, ax, ay + step * 0.45, ksz, ksz, "down", "▼", [148, 163, 184]));
                controls.push(kb_btn("fl_left", ControlGroup::LeftPrimary, ControlShape::Circle, ax - step * 0.95, ay - step * 0.25, ksz, ksz, "left", "◀", [148, 163, 184]));
                controls.push(kb_btn("fl_right", ControlGroup::LeftPrimary, ControlShape::Circle, ax + step * 0.95, ay - step * 0.25, ksz, ksz, "right", "▶", [148, 163, 184]));

                let kw = (0.94 * u).clamp(34.0, 44.0);
                let kh = (0.74 * u).clamp(28.0, 36.0);
                let rx_end = w - safe_r;
                let ry_bot = pad_bottom - 20.0;
                let ry_top = ry_bot - kh - 8.0;
                controls.push(kb_btn("fl_spc", ControlGroup::RightPrimary, ControlShape::Pill, rx_end - kw * 0.5, ry_bot, kw, kh, "space", "SPC", [244, 114, 182]));
                controls.push(kb_btn("fl_z", ControlGroup::RightPrimary, ControlShape::Pill, rx_end - kw * 1.62, ry_bot, kw, kh, "z", "Z", [244, 114, 182]));
                controls.push(kb_btn("fl_x", ControlGroup::RightPrimary, ControlShape::Pill, rx_end - kw * 1.62, ry_top, kw, kh, "x", "X", [148, 163, 184]));
                controls.push(kb_btn("fl_ent", ControlGroup::RightPrimary, ControlShape::Pill, rx_end - kw * 0.5, ry_top, kw, kh, "enter", "ENT", [148, 163, 184]));
                let (ime_cx, ime_cy, hide_cx, hide_cy) = if usable_w < 500.0 {
                    (center_x, ry_top, center_x, ry_bot)
                } else {
                    (center_x - 36.0, center_y, center_x + 36.0, center_y)
                };
                controls.push(ResolvedControl {
                    id: "flash_ime",
                    kind: ControlKind::ActionToggle(4),
                    shape: ControlShape::Pill,
                    group: ControlGroup::AuxCluster as u8,
                    cx: ime_cx,
                    cy: ime_cy,
                    w: 62.0,
                    h: 26.0,
                    bit: 0,
                    keyboard_key: None,
                    label: "⌨ IME",
                    accent: [96, 165, 250],
                    group_opacity: 1.0,
                    is_latch: false,
                    turbo_capable: false,
                    octagon: false,
                });
                controls.push(ResolvedControl {
                    id: "flash_hide",
                    kind: ControlKind::ActionToggle(3),
                    shape: ControlShape::Pill,
                    group: ControlGroup::AuxCluster as u8,
                    cx: hide_cx,
                    cy: hide_cy,
                    w: 62.0,
                    h: 26.0,
                    bit: 0,
                    keyboard_key: None,
                    label: "Hide ▼",
                    accent: [148, 163, 184],
                    group_opacity: 1.0,
                    is_latch: false,
                    turbo_capable: false,
                    octagon: false,
                });
            }
        }
        PadTemplateId::JavaKeypad => {
            // Left: 5向导航 + 中央 OK(enter) + Soft1(q)/Soft2(w)
            let nav_x = safe_l + 1.32 * u;
            let nav_y = base_bottom - 1.50 * u;
            let n_r = (0.80 * u).clamp(32.0, 42.0);
            let n_sz = (0.76 * u).clamp(30.0, 40.0);
            controls.push(kb_btn("j_up", ControlGroup::LeftPrimary, ControlShape::PhoneKey, nav_x, nav_y - n_r, n_sz, n_sz, "up", "▲", [148, 163, 184]));
            controls.push(kb_btn("j_down", ControlGroup::LeftPrimary, ControlShape::PhoneKey, nav_x, nav_y + n_r, n_sz, n_sz, "down", "▼", [148, 163, 184]));
            controls.push(kb_btn("j_left", ControlGroup::LeftPrimary, ControlShape::PhoneKey, nav_x - n_r, nav_y, n_sz, n_sz, "left", "◀", [148, 163, 184]));
            controls.push(kb_btn("j_right", ControlGroup::LeftPrimary, ControlShape::PhoneKey, nav_x + n_r, nav_y, n_sz, n_sz, "right", "▶", [148, 163, 184]));
            controls.push(kb_btn("j_ok", ControlGroup::LeftPrimary, ControlShape::Circle, nav_x, nav_y, (0.72 * u).clamp(28.0, 38.0), (0.72 * u).clamp(28.0, 38.0), "enter", "OK", [56, 189, 248]));

            let soft_y = (nav_y - n_r - 0.86 * u).max(safe_t + 34.0);
            let sw = (1.12 * u).clamp(44.0, 58.0);
            let sh = 26.0;
            controls.push(kb_btn("j_s1", ControlGroup::LeftShoulder, ControlShape::Pill, nav_x - sw * 0.56, soft_y, sw, sh, "q", "L-SOFT", [52, 211, 153]));
            controls.push(kb_btn("j_s2", ControlGroup::LeftShoulder, ControlShape::Pill, nav_x + sw * 0.56, soft_y, sw, sh, "w", "R-SOFT", [251, 113, 133]));

            // Right: 3x4 手机实体键盘 (1-9, *, 0, #)
            let kw = (0.86 * u).clamp(34.0, 46.0);
            let kh = (0.64 * u).clamp(26.0, 34.0);
            let gap = 4.0;
            let pitch_x = kw + gap;
            let pitch_y = kh + gap;
            let col2_x = w - safe_r - kw * 0.5;
            let col1_x = col2_x - pitch_x;
            let col0_x = col1_x - pitch_x;
            let row3_y = pad_bottom - kh * 0.5 - 4.0;
            let keys: [(&str, &str); 12] = [
                ("1", "1"), ("2", "2"), ("3", "3"),
                ("4", "4"), ("5", "5"), ("6", "6"),
                ("7", "7"), ("8", "8"), ("9", "9"),
                ("*", "*"), ("0", "0"), ("#", "#"),
            ];
            let ids = ["j1", "j2", "j3", "j4", "j5", "j6", "j7", "j8", "j9", "j_star", "j0", "j_hash"];
            for (idx, ((key, lbl), id)) in keys.iter().zip(ids.iter()).enumerate() {
                let r = (3 - idx / 3) as f32;
                let cx = match idx % 3 {
                    0 => col0_x,
                    1 => col1_x,
                    _ => col2_x,
                };
                let cy = row3_y - r * pitch_y;
                controls.push(kb_btn(id, ControlGroup::RightPrimary, ControlShape::PhoneKey, cx, cy, kw, kh, key, lbl, [148, 163, 184]));
            }
        }
    }

    // 应用用户分组自定义偏移/缩放/透明度/隐藏，并保证严格安全边界不越出屏幕
    let pad_origin_bounds = |c: &mut ResolvedControl, group: &GroupTransform| {
        c.w = (c.w * group.scale).max(16.0);
        c.h = (c.h * group.scale).max(16.0);
        c.cx += group.dx_norm * w;
        c.cy += group.dy_norm * h;
        c.cx = c.cx.clamp(opts.inset_left + c.w * 0.5, (w - opts.inset_right - c.w * 0.5).max(opts.inset_left + c.w * 0.5));
        c.cy = c.cy.clamp(safe_t + c.h * 0.5, (h - opts.inset_bottom - c.h * 0.5).max(safe_t + c.h * 0.5));
        c.group_opacity = group.opacity;
    };

    let mut kept_map = vec![None; controls.len()];
    let mut filtered = Vec::with_capacity(controls.len());
    for (old_idx, mut ctrl) in controls.into_iter().enumerate() {
        let g = opts.custom_layout.groups[(ctrl.group as usize).min(5)].normalized();
        if g.hidden {
            continue;
        }
        pad_origin_bounds(&mut ctrl, &g);
        kept_map[old_idx] = Some(filtered.len());
        filtered.push(ctrl);
    }

    let mapped_bridges: Vec<ChordBridge> = bridges
        .into_iter()
        .filter_map(|br| match (kept_map[br.a_idx], kept_map[br.b_idx]) {
            (Some(a), Some(b)) => Some(ChordBridge {
                a_idx: a,
                b_idx: b,
                combo_bit: br.combo_bit,
            }),
            _ => None,
        })
        .collect();

    SolvedPadLayout {
        template,
        unit: u,
        pad_top,
        pad_bottom,
        controls: filtered,
        bridges: mapped_bridges,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platforms;

    #[test]
    fn all_28_platforms_fit_bounds_and_never_overlap_across_viewports() {
        assert_eq!(platforms::all().len(), 28);
        let viewports = [
            (914.0f32, 411.0f32, true, 360.0f32, "20:9 landscape"),
            (822.85, 411.4, true, 360.0, "18:9 AVD landscape"),
            (640.0, 360.0, true, 300.0, "16:9 compact landscape"),
            (411.0, 914.0, false, 390.0, "20:9 portrait"),
            (360.0, 640.0, false, 315.0, "16:9 compact portrait"),
        ];

        for p in platforms::all() {
            let tpl = template_for_platform(p.id);
            for (cw, ch, land, p_top, vname) in viewports {
                for claw in [false, true] {
                    if claw && !land {
                        continue;
                    }
                    let opts = SolveOpts {
                        canvas_w: cw,
                        canvas_h: ch,
                        inset_left: if land { 24.0 } else { 14.0 },
                        inset_right: 18.0,
                        inset_top: if land { 12.0 } else { 24.0 },
                        inset_bottom: 14.0,
                        portrait_pad_top: p_top,
                        landscape: land,
                        size_index: 1,
                        position_index: 0,
                        claw_shoulders: claw,
                        ..Default::default()
                    };
                    let solved = solve_layout(p.id, &opts);
                    assert_eq!(solved.template, tpl);
                    assert!(!solved.controls.is_empty(), "{} ({vname}) had 0 controls", p.id);

                    // 1. 全控件严格在安全画布内
                    for c in &solved.controls {
                        assert!(
                            c.cx - c.w * 0.5 >= 0.0 && c.cx + c.w * 0.5 <= cw + 0.5,
                            "{} {} out of X bounds in {vname}: cx={} w={} cw={cw}",
                            p.id, c.id, c.cx, c.w
                        );
                        assert!(
                            c.cy - c.h * 0.5 >= 0.0 && c.cy + c.h * 0.5 <= ch + 0.5,
                            "{} {} out of Y bounds in {vname}: cy={} h={} ch={ch}",
                            p.id, c.id, c.cy, c.h
                        );
                    }

                    // 2. 所有控件严禁碰撞重叠（圆形采用欧氏圆距，矩形采用轴对齐包围盒）
                    for i in 0..solved.controls.len() {
                        for j in (i + 1)..solved.controls.len() {
                            let a = &solved.controls[i];
                            let b = &solved.controls[j];
                            let dx = (a.cx - b.cx).abs();
                            let dy = (a.cy - b.cy).abs();
                            let both_round = matches!(
                                a.shape,
                                ControlShape::Circle | ControlShape::JoystickRing | ControlShape::OctagonStick
                            ) && matches!(
                                b.shape,
                                ControlShape::Circle | ControlShape::JoystickRing | ControlShape::OctagonStick
                            );
                            if both_round {
                                let dist = dx.hypot(dy);
                                let min_dist = (a.w.max(a.h) + b.w.max(b.h)) * 0.46;
                                assert!(
                                    dist >= min_dist,
                                    "circle overlap in {} ({vname}, claw={claw}): {} ({:.1},{:.1} {}x{}) vs {} ({:.1},{:.1} {}x{}) dist={dist:.1}<{min_dist:.1}",
                                    p.id, a.id, a.cx, a.cy, a.w, a.h, b.id, b.cx, b.cy, b.w, b.h
                                );
                            } else {
                                let min_x = (a.w + b.w) * 0.44;
                                let min_y = (a.h + b.h) * 0.44;
                                assert!(
                                    dx >= min_x || dy >= min_y,
                                    "box overlap in {} ({vname}, claw={claw}): {} ({:.1},{:.1} {}x{}) vs {} ({:.1},{:.1} {}x{})",
                                    p.id, a.id, a.cx, a.cy, a.w, a.h, b.id, b.cx, b.cy, b.w, b.h
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn nes_classic_2160x1080_preserves_instrumented_hit_coordinates() {
        for inset in [0.0f32, 24.0] {
            let opts = SolveOpts {
                canvas_w: 822.85,
                canvas_h: 411.4,
                inset_left: inset,
                inset_right: inset,
                inset_top: 14.0,
                inset_bottom: 14.0,
                landscape: true,
                size_index: 1,
                position_index: 0,
                ..Default::default()
            };
            let solved = solve_layout("nes", &opts);
            let dpad = solved.controls.iter().find(|c| c.id == "dpad").unwrap();
            let btn_a = solved.controls.iter().find(|c| c.id == "btn_a").unwrap();
            let btn_b = solved.controls.iter().find(|c| c.id == "btn_b").unwrap();

            // Instrumented (174, 215) falls inside D-Pad 0.56 capture half and upper-right quadrant
            let half = dpad.w.max(dpad.h) * 0.56;
            assert!((174.0 - dpad.cx).abs() <= half && (215.0 - dpad.cy).abs() <= half);
            assert!(174.0 > dpad.cx && 215.0 < dpad.cy);

            // Instrumented (742, 244) hits A
            assert!((742.0 - btn_a.cx).hypot(244.0 - btn_a.cy) <= btn_a.w * 0.56);
            // Instrumented (672, 284) hits B
            assert!((672.0 - btn_b.cx).hypot(284.0 - btn_b.cy) <= btn_b.w * 0.56);
        }
    }
}
