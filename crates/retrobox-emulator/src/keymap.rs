//! 各平台核心与界面 UI 的独立键盘 / 手柄映射架构。
//!
//! 设计原则（无全局默认继承）：
//! - `"ui"` 作用域管理桌面与大屏导航交互（菜单、确认、返回、标签切换、快捷热键）；
//! - 28 个模拟核心各自拥有独立的 [`CoreInputProfile`]：包含专属按键集合、最适合该机种
//!   手感/按键语义的默认键盘与手柄映射，以及摇杆/震动/体感/触控/键盘直通等特殊能力声明；
//! - 任意核心的修改与重置仅影响当前核心，绝不从全局共享默认继承或互相污染。

use std::collections::BTreeMap;

pub const SCOPE_UI: &str = "ui";

/// Libretro Joypad 按键位索引。
pub const BIT_B: u8 = 0;
pub const BIT_Y: u8 = 1;
pub const BIT_SELECT: u8 = 2;
pub const BIT_START: u8 = 3;
pub const BIT_UP: u8 = 4;
pub const BIT_DOWN: u8 = 5;
pub const BIT_LEFT: u8 = 6;
pub const BIT_RIGHT: u8 = 7;
pub const BIT_A: u8 = 8;
pub const BIT_X: u8 = 9;
pub const BIT_L: u8 = 10;
pub const BIT_R: u8 = 11;
pub const BIT_L2: u8 = 12;
pub const BIT_R2: u8 = 13;
pub const BIT_L3: u8 = 14;
pub const BIT_R3: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorePadLayout {
    UiNav,
    Dpad2Btn,
    Dpad4Btn,
    DualScreen,
    Sega6Btn,
    N64,
    GameCube,
    PlayStation,
    ModernDual,
    Arcade6Btn,
    MobileWeb,
}

#[derive(Clone, Copy, Debug)]
pub struct ActionSpec {
    pub action: &'static str,
    pub bit: Option<u8>,
    pub label_en: &'static str,
    pub label_zh: &'static str,
    pub default_key: &'static str,
    pub default_pad: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct CoreInputProfile {
    pub scope: &'static str,
    pub layout: CorePadLayout,
    pub actions: &'static [ActionSpec],
    pub key_aliases: &'static [(&'static str, &'static str)],
    pub has_analog_sticks: bool,
    pub right_stick_as_c_buttons: bool,
    pub supports_rumble: bool,
    pub supports_motion: bool,
    pub supports_touch: bool,
    pub supports_keyboard_callback: bool,
    pub default_keyboard_passthrough: bool,
    pub supports_psv_rear_touch: bool,
    pub summary_en: &'static str,
    pub summary_zh: &'static str,
}

/// 兼容索引：Retropad 16 位标准按键序（用于测试夹具与全键位枚举）。
pub const ACTION_DEFAULTS: &[(&str, u8, &str)] = &[
    ("up", BIT_UP, "up"),
    ("down", BIT_DOWN, "down"),
    ("left", BIT_LEFT, "left"),
    ("right", BIT_RIGHT, "right"),
    ("a", BIT_A, "j"),
    ("b", BIT_B, "k"),
    ("x", BIT_X, "u"),
    ("y", BIT_Y, "i"),
    ("l", BIT_L, "q"),
    ("r", BIT_R, "e"),
    ("start", BIT_START, "enter"),
    ("select", BIT_SELECT, "backspace"),
    ("l2", BIT_L2, "1"),
    ("r2", BIT_R2, "2"),
    ("l3", BIT_L3, "3"),
    ("r3", BIT_R3, "4"),
];

/// 标准物理手柄按钮编码序（用于编码 `raw_gamepad_mask` 与按键捕获归一化）。
pub const GAMEPAD_BUTTON_DEFAULTS: &[(&str, u8, &str)] = &[
    ("up", BIT_UP, "dpad_up"),
    ("down", BIT_DOWN, "dpad_down"),
    ("left", BIT_LEFT, "dpad_left"),
    ("right", BIT_RIGHT, "dpad_right"),
    ("a", BIT_A, "south"),
    ("b", BIT_B, "east"),
    ("x", BIT_X, "north"),
    ("y", BIT_Y, "west"),
    ("l", BIT_L, "l1"),
    ("r", BIT_R, "r1"),
    ("start", BIT_START, "start"),
    ("select", BIT_SELECT, "select"),
    ("l2", BIT_L2, "l2"),
    ("r2", BIT_R2, "r2"),
    ("l3", BIT_L3, "l3"),
    ("r3", BIT_R3, "r3"),
];

/// 所有标准化物理手柄编码（供 UI/设备高亮与捕获校验）。
pub const CANONICAL_PAD_CODES: &[&str] = &[
    "dpad_up",
    "dpad_down",
    "dpad_left",
    "dpad_right",
    "south",
    "east",
    "west",
    "north",
    "l1",
    "r1",
    "l2",
    "r2",
    "l3",
    "r3",
    "start",
    "select",
    "mode",
];

const fn act(
    action: &'static str,
    bit: Option<u8>,
    label_en: &'static str,
    label_zh: &'static str,
    default_key: &'static str,
    default_pad: &'static str,
) -> ActionSpec {
    ActionSpec {
        action,
        bit,
        label_en,
        label_zh,
        default_key,
        default_pad,
    }
}

const UI_ACTIONS: &[ActionSpec] = &[
    act("up", None, "Navigate Up", "向上选择", "up", "dpad_up"),
    act("down", None, "Navigate Down", "向下选择", "down", "dpad_down"),
    act("left", None, "Navigate Left", "向左选择", "left", "dpad_left"),
    act("right", None, "Navigate Right", "向右选择", "right", "dpad_right"),
    act("a", None, "Confirm / Launch", "确认 / 启动", "enter", "south"),
    act("b", None, "Back / Cancel", "返回 / 取消", "escape", "east"),
    act("x", None, "Details & Actions", "详情 / 更多操作", "x", "west"),
    act("y", None, "Favorite / Quick Tool", "收藏 / 快捷工具", "v", "north"),
    act("l", None, "Prev Page", "上一页面 (LB)", "q", "l1"),
    act("r", None, "Next Page", "下一页面 (RB)", "e", "r1"),
    act("l2", None, "Prev Filter Chip", "上一筛选分组 (LT)", "1", "l2"),
    act("r2", None, "Next Filter Chip", "下一筛选分组 (RT)", "2", "r2"),
    act("start", None, "Main Menu / Pause", "主菜单 / 确认", "m", "start"),
    act("select", None, "Search Games", "搜索游戏", "c", "select"),
];

const UI_ALIASES: &[(&str, &str)] = &[
    ("space", "a"),
    ("backspace", "b"),
    ("f", "x"),
    ("y", "y"),
];

const NES_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("a", Some(BIT_A), "A (Action)", "A 键（动作/跳跃）", "j", "east"),
    act("b", Some(BIT_B), "B (Cancel/Run)", "B 键（攻击/加速）", "k", "south"),
    act("start", Some(BIT_START), "Start", "Start 开始", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select 选择", "backspace", "select"),
];

const WASD_2BTN_ALIASES: &[(&str, &str)] = &[
    ("w", "up"),
    ("s", "down"),
    ("a", "left"),
    ("d", "right"),
    ("z", "a"),
    ("x", "b"),
];

const SNES_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("a", Some(BIT_A), "A (Right)", "A 键（右）", "j", "east"),
    act("b", Some(BIT_B), "B (Bottom)", "B 键（下）", "k", "south"),
    act("x", Some(BIT_X), "X (Top)", "X 键（上）", "u", "north"),
    act("y", Some(BIT_Y), "Y (Left)", "Y 键（左）", "i", "west"),
    act("l", Some(BIT_L), "L Shoulder", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Shoulder", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
];

const GBA_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("a", Some(BIT_A), "A (Confirm)", "A 键（确认）", "j", "east"),
    act("b", Some(BIT_B), "B (Cancel)", "B 键（返回）", "k", "south"),
    act("l", Some(BIT_L), "L Trigger", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Trigger", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
];

const NDS_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("a", Some(BIT_A), "A (Right)", "A 键（右）", "j", "east"),
    act("b", Some(BIT_B), "B (Bottom)", "B 键（下）", "k", "south"),
    act("x", Some(BIT_X), "X (Top)", "X 键（上）", "u", "north"),
    act("y", Some(BIT_Y), "Y (Left)", "Y 键（左）", "i", "west"),
    act("l", Some(BIT_L), "L Trigger", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Trigger", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
    act("l2", Some(BIT_L2), "Swap Screens", "切换主/副屏 (L2)", "1", "l2"),
    act("r2", Some(BIT_R2), "Mic Noise / Lid", "麦克风吹气 / 合盖 (R2)", "2", "r2"),
];

const THREEDS_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "t", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "g", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "f", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "h", "dpad_right"),
    act("a", Some(BIT_A), "A (Right)", "A 键（右）", "j", "east"),
    act("b", Some(BIT_B), "B (Bottom)", "B 键（下）", "k", "south"),
    act("x", Some(BIT_X), "X (Top)", "X 键（上）", "u", "north"),
    act("y", Some(BIT_Y), "Y (Left)", "Y 键（左）", "i", "west"),
    act("l", Some(BIT_L), "L Shoulder", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Shoulder", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
    act("l2", Some(BIT_L2), "ZL Shoulder", "ZL 肩键", "1", "l2"),
    act("r2", Some(BIT_R2), "ZR Shoulder", "ZR 肩键", "2", "r2"),
    act("l3", Some(BIT_L3), "Swap Screen", "快捷切换主副屏 (L3)", "3", "l3"),
    act("r3", Some(BIT_R3), "Home / Touch Aux", "Home / 辅助 (R3)", "4", "r3"),
    act("ls_up", None, "Circle Pad Up", "类比滑杆 上（左摇杆）", "w", ""),
    act("ls_down", None, "Circle Pad Down", "类比滑杆 下（左摇杆）", "s", ""),
    act("ls_left", None, "Circle Pad Left", "类比滑杆 左（左摇杆）", "a", ""),
    act("ls_right", None, "Circle Pad Right", "类比滑杆 右（左摇杆）", "d", ""),
    act("rs_up", None, "C-Stick Up", "C 摇杆 上（右摇杆）", "up", ""),
    act("rs_down", None, "C-Stick Down", "C 摇杆 下（右摇杆）", "down", ""),
    act("rs_left", None, "C-Stick Left", "C 摇杆 左（右摇杆）", "left", ""),
    act("rs_right", None, "C-Stick Right", "C 摇杆 右（右摇杆）", "right", ""),
];

const N64_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "t", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "g", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "f", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "h", "dpad_right"),
    act("b", Some(BIT_B), "A Button (Blue)", "A 键（主确认）", "j", "south"),
    act("y", Some(BIT_Y), "B Button (Green)", "B 键（攻击/次要）", "k", "west"),
    act("a", Some(BIT_A), "C-Down", "C-下", "u", "east"),
    act("x", Some(BIT_X), "C-Up", "C-上", "i", "north"),
    act("l", Some(BIT_L), "L Shoulder", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Shoulder", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("l2", Some(BIT_L2), "Z Trigger", "Z 扳机", "space", "l2"),
    act("r2", Some(BIT_R2), "C-Mode Modifier", "C 键组合修饰", "2", "r2"),
    act("l3", Some(BIT_L3), "C-Left", "C-左", "3", "l3"),
    act("r3", Some(BIT_R3), "C-Right", "C-右", "4", "r3"),
    act("ls_up", None, "Control Stick Up", "摇杆 上（移动）", "w", ""),
    act("ls_down", None, "Control Stick Down", "摇杆 下（移动）", "s", ""),
    act("ls_left", None, "Control Stick Left", "摇杆 左（移动）", "a", ""),
    act("ls_right", None, "Control Stick Right", "摇杆 右（移动）", "d", ""),
    act("rs_up", None, "C-Up (R-Stick)", "C-上（右摇杆）", "up", ""),
    act("rs_down", None, "C-Down (R-Stick)", "C-下（右摇杆）", "down", ""),
    act("rs_left", None, "C-Left (R-Stick)", "C-左（右摇杆）", "left", ""),
    act("rs_right", None, "C-Right (R-Stick)", "C-右（右摇杆）", "right", ""),
];

const GC_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "t", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "g", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "f", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "h", "dpad_right"),
    act("b", Some(BIT_B), "A Button (Green)", "A 键（绿色主确认）", "j", "south"),
    act("y", Some(BIT_Y), "B Button (Red)", "B 键（红色返回）", "k", "west"),
    act("a", Some(BIT_A), "X Button (Right)", "X 键（右）", "u", "east"),
    act("x", Some(BIT_X), "Y Button (Top)", "Y 键（上）", "i", "north"),
    act("l", Some(BIT_L), "L Shoulder", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "Z Button", "Z 键", "e", "r1"),
    act("start", Some(BIT_START), "Start / Pause", "Start / 暂停", "enter", "start"),
    act("l2", Some(BIT_L2), "L Trigger (Analog)", "L 模拟扳机", "1", "l2"),
    act("r2", Some(BIT_R2), "R Trigger (Analog)", "R 模拟扳机", "2", "r2"),
    act("ls_up", None, "Control Stick Up", "左摇杆 上（移动）", "w", ""),
    act("ls_down", None, "Control Stick Down", "左摇杆 下（移动）", "s", ""),
    act("ls_left", None, "Control Stick Left", "左摇杆 左（移动）", "a", ""),
    act("ls_right", None, "Control Stick Right", "左摇杆 右（移动）", "d", ""),
    act("rs_up", None, "C-Stick Up", "C 摇杆 上（视角）", "up", ""),
    act("rs_down", None, "C-Stick Down", "C 摇杆 下（视角）", "down", ""),
    act("rs_left", None, "C-Stick Left", "C 摇杆 左（视角）", "left", ""),
    act("rs_right", None, "C-Stick Right", "C 摇杆 右（视角）", "right", ""),
];

const WIIU_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "t", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "g", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "f", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "h", "dpad_right"),
    act("a", Some(BIT_A), "A (Right)", "A 键（右）", "j", "east"),
    act("b", Some(BIT_B), "B (Bottom)", "B 键（下）", "k", "south"),
    act("x", Some(BIT_X), "X (Top)", "X 键（上）", "u", "north"),
    act("y", Some(BIT_Y), "Y (Left)", "Y 键（左）", "i", "west"),
    act("l", Some(BIT_L), "L Bumper", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Bumper", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "+ (Start)", "+ 键（开始）", "enter", "start"),
    act("select", Some(BIT_SELECT), "- (Select)", "- 键（选择）", "backspace", "select"),
    act("l2", Some(BIT_L2), "ZL Trigger", "ZL 扳机", "1", "l2"),
    act("r2", Some(BIT_R2), "ZR Trigger", "ZR 扳机", "2", "r2"),
    act("l3", Some(BIT_L3), "L3 (Left Stick)", "L3 按下左摇杆", "3", "l3"),
    act("r3", Some(BIT_R3), "R3 / Blow Mic", "R3 / 麦克风", "4", "r3"),
    act("ls_up", None, "Move Up (LS)", "移动 上（左摇杆）", "w", ""),
    act("ls_down", None, "Move Down (LS)", "移动 下（左摇杆）", "s", ""),
    act("ls_left", None, "Move Left (LS)", "移动 左（左摇杆）", "a", ""),
    act("ls_right", None, "Move Right (LS)", "移动 右（左摇杆）", "d", ""),
    act("rs_up", None, "Look Up (RS)", "视角 上（右摇杆）", "up", ""),
    act("rs_down", None, "Look Down (RS)", "视角 下（右摇杆）", "down", ""),
    act("rs_left", None, "Look Left (RS)", "视角 左（右摇杆）", "left", ""),
    act("rs_right", None, "Look Right (RS)", "视角 右（右摇杆）", "right", ""),
];

const SEGA_MD_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "方向键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "方向键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "方向键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "方向键 右", "right", "dpad_right"),
    act("y", Some(BIT_Y), "A (Left)", "A 键（下左）", "j", "west"),
    act("b", Some(BIT_B), "B (Middle)", "B 键（下中）", "k", "south"),
    act("a", Some(BIT_A), "C (Right)", "C 键（下右）", "l", "east"),
    act("l", Some(BIT_L), "X (6-Btn)", "X 键（上左）", "u", "l1"),
    act("x", Some(BIT_X), "Y (6-Btn)", "Y 键（上中）", "i", "north"),
    act("r", Some(BIT_R), "Z (6-Btn)", "Z 键（上右）", "o", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Mode", "Mode 模式", "backspace", "select"),
];

const SATURN_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "方向键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "方向键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "方向键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "方向键 右", "right", "dpad_right"),
    act("y", Some(BIT_Y), "A Button", "A 键（下左）", "j", "west"),
    act("b", Some(BIT_B), "B Button", "B 键（下中）", "k", "south"),
    act("a", Some(BIT_A), "C Button", "C 键（下右）", "l", "east"),
    act("l", Some(BIT_L), "X Button", "X 键（上左）", "u", "l1"),
    act("x", Some(BIT_X), "Y Button", "Y 键（上中）", "i", "north"),
    act("r", Some(BIT_R), "Z Button", "Z 键（上右）", "o", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("l2", Some(BIT_L2), "L Trigger", "L 左扳机", "q", "l2"),
    act("r2", Some(BIT_R2), "R Trigger", "R 右扳机", "e", "r2"),
];

const DREAMCAST_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "A (South)", "A 键（确认）", "j", "south"),
    act("a", Some(BIT_A), "B (East)", "B 键（返回）", "k", "east"),
    act("y", Some(BIT_Y), "X (West)", "X 键（左）", "u", "west"),
    act("x", Some(BIT_X), "Y (North)", "Y 键（上）", "i", "north"),
    act("l2", Some(BIT_L2), "L Analog Trigger", "L 模拟扳机", "q", "l2"),
    act("r2", Some(BIT_R2), "R Analog Trigger", "R 模拟扳机", "e", "r2"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("ls_up", None, "Analog Stick Up", "摇杆 上（移动）", "w", ""),
    act("ls_down", None, "Analog Stick Down", "摇杆 下（移动）", "s", ""),
    act("ls_left", None, "Analog Stick Left", "摇杆 左（移动）", "a", ""),
    act("ls_right", None, "Analog Stick Right", "摇杆 右（移动）", "d", ""),
];

const SMS_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "方向键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "方向键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "方向键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "方向键 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "Button 1 / Start", "1 号键", "j", "south"),
    act("a", Some(BIT_A), "Button 2", "2 号键", "k", "east"),
    act("start", Some(BIT_START), "Pause", "暂停键", "enter", "start"),
];

const ATARI_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "Stick Up", "摇杆 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "Stick Down", "摇杆 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "Stick Left", "摇杆 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "Stick Right", "摇杆 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "Fire Button", "开火 / Fire", "space", "south"),
    act("start", Some(BIT_START), "Game Reset", "Game Reset 重置", "enter", "start"),
    act("select", Some(BIT_SELECT), "Game Select", "Game Select 选关", "backspace", "select"),
];

const PCE_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("a", Some(BIT_A), "Button I", "I 键", "j", "east"),
    act("b", Some(BIT_B), "Button II", "II 键", "k", "south"),
    act("y", Some(BIT_Y), "Button III", "III 键（六键）", "l", "west"),
    act("x", Some(BIT_X), "Button IV", "IV 键（六键）", "u", "north"),
    act("l", Some(BIT_L), "Button V", "V 键（六键）", "i", "l1"),
    act("r", Some(BIT_R), "Button VI", "VI 键（六键）", "o", "r1"),
    act("start", Some(BIT_START), "Run", "Run 运行", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select 选择", "backspace", "select"),
];

const WONDERSWAN_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "X1 Up", "X 十字 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "X3 Down", "X 十字 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "X4 Left", "X 十字 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "X2 Right", "X 十字 右", "right", "dpad_right"),
    act("a", Some(BIT_A), "A Button", "A 键", "j", "east"),
    act("b", Some(BIT_B), "B Button", "B 键", "k", "south"),
    act("y", Some(BIT_Y), "Y4 Left", "Y 辅键 左", "u", "west"),
    act("x", Some(BIT_X), "Y1 Up", "Y 辅键 上", "i", "north"),
    act("l", Some(BIT_L), "Y3 Down", "Y 辅键 下", "q", "l1"),
    act("r", Some(BIT_R), "Y2 Right", "Y 辅键 右", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
];

const NGP_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "Stick Up", "微动摇杆 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "Stick Down", "微动摇杆 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "Stick Left", "微动摇杆 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "Stick Right", "微动摇杆 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "A Button", "A 键", "j", "south"),
    act("a", Some(BIT_A), "B Button", "B 键", "k", "east"),
    act("start", Some(BIT_START), "Option", "Option 选项", "enter", "start"),
];

const PS_DUALSHOCK_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "Cross (×)", "× 交叉键", "j", "south"),
    act("a", Some(BIT_A), "Circle (○)", "○ 圆圈键", "k", "east"),
    act("y", Some(BIT_Y), "Square (□)", "□ 方形键", "u", "west"),
    act("x", Some(BIT_X), "Triangle (△)", "△ 三角键", "i", "north"),
    act("l", Some(BIT_L), "L1", "L1", "q", "l1"),
    act("r", Some(BIT_R), "R1", "R1", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
    act("l2", Some(BIT_L2), "L2 Trigger", "L2 扳机", "1", "l2"),
    act("r2", Some(BIT_R2), "R2 Trigger", "R2 扳机", "2", "r2"),
    act("l3", Some(BIT_L3), "L3", "L3", "3", "l3"),
    act("r3", Some(BIT_R3), "R3", "R3", "4", "r3"),
];

const PS2_DUALSHOCK_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "t", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "g", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "f", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "h", "dpad_right"),
    act("b", Some(BIT_B), "Cross (×)", "× 交叉键", "j", "south"),
    act("a", Some(BIT_A), "Circle (○)", "○ 圆圈键", "k", "east"),
    act("y", Some(BIT_Y), "Square (□)", "□ 方形键", "u", "west"),
    act("x", Some(BIT_X), "Triangle (△)", "△ 三角键", "i", "north"),
    act("l", Some(BIT_L), "L1", "L1", "q", "l1"),
    act("r", Some(BIT_R), "R1", "R1", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
    act("l2", Some(BIT_L2), "L2 Trigger", "L2 扳机", "1", "l2"),
    act("r2", Some(BIT_R2), "R2 Trigger", "R2 扳机", "2", "r2"),
    act("l3", Some(BIT_L3), "L3", "L3", "3", "l3"),
    act("r3", Some(BIT_R3), "R3", "R3", "4", "r3"),
    act("ls_up", None, "Move Up (LS)", "移动 上（左摇杆）", "w", ""),
    act("ls_down", None, "Move Down (LS)", "移动 下（左摇杆）", "s", ""),
    act("ls_left", None, "Move Left (LS)", "移动 左（左摇杆）", "a", ""),
    act("ls_right", None, "Move Right (LS)", "移动 右（左摇杆）", "d", ""),
    act("rs_up", None, "Look Up (RS)", "视角 上（右摇杆）", "up", ""),
    act("rs_down", None, "Look Down (RS)", "视角 下（右摇杆）", "down", ""),
    act("rs_left", None, "Look Left (RS)", "视角 左（右摇杆）", "left", ""),
    act("rs_right", None, "Look Right (RS)", "视角 右（右摇杆）", "right", ""),
];

const PSP_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "Cross (×)", "× 交叉键", "j", "south"),
    act("a", Some(BIT_A), "Circle (○)", "○ 圆圈键", "k", "east"),
    act("y", Some(BIT_Y), "Square (□)", "□ 方形键", "u", "west"),
    act("x", Some(BIT_X), "Triangle (△)", "△ 三角键", "i", "north"),
    act("l", Some(BIT_L), "L Trigger", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Trigger", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
    act("ls_up", None, "Analog Up", "类比摇杆 上（移动）", "w", ""),
    act("ls_down", None, "Analog Down", "类比摇杆 下（移动）", "s", ""),
    act("ls_left", None, "Analog Left", "类比摇杆 左（移动）", "a", ""),
    act("ls_right", None, "Analog Right", "类比摇杆 右（移动）", "d", ""),
];

const PSV_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "D-Pad Up", "十字键 上", "t", "dpad_up"),
    act("down", Some(BIT_DOWN), "D-Pad Down", "十字键 下", "g", "dpad_down"),
    act("left", Some(BIT_LEFT), "D-Pad Left", "十字键 左", "f", "dpad_left"),
    act("right", Some(BIT_RIGHT), "D-Pad Right", "十字键 右", "h", "dpad_right"),
    act("b", Some(BIT_B), "Cross (×)", "× 交叉键", "j", "south"),
    act("a", Some(BIT_A), "Circle (○)", "○ 圆圈键", "k", "east"),
    act("y", Some(BIT_Y), "Square (□)", "□ 方形键", "u", "west"),
    act("x", Some(BIT_X), "Triangle (△)", "△ 三角键", "i", "north"),
    act("l", Some(BIT_L), "L Shoulder", "L 肩键", "q", "l1"),
    act("r", Some(BIT_R), "R Shoulder", "R 肩键", "e", "r1"),
    act("start", Some(BIT_START), "Start", "Start", "enter", "start"),
    act("select", Some(BIT_SELECT), "Select", "Select", "backspace", "select"),
    act("l2", Some(BIT_L2), "Rear Touch Enable (L2)", "背部触控 (L2)", "1", "l2"),
    act("r2", Some(BIT_R2), "Rear Touch Aux (R2)", "背触右扩展 (R2)", "2", "r2"),
    act("ls_up", None, "Move Up (LS)", "移动 上（左摇杆）", "w", ""),
    act("ls_down", None, "Move Down (LS)", "移动 下（左摇杆）", "s", ""),
    act("ls_left", None, "Move Left (LS)", "移动 左（左摇杆）", "a", ""),
    act("ls_right", None, "Move Right (LS)", "移动 右（左摇杆）", "d", ""),
    act("rs_up", None, "Look Up (RS)", "视角 上（右摇杆）", "up", ""),
    act("rs_down", None, "Look Down (RS)", "视角 下（右摇杆）", "down", ""),
    act("rs_left", None, "Look Left (RS)", "视角 左（右摇杆）", "left", ""),
    act("rs_right", None, "Look Right (RS)", "视角 右（右摇杆）", "right", ""),
];

const ARCADE_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "Stick Up", "摇杆 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "Stick Down", "摇杆 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "Stick Left", "摇杆 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "Stick Right", "摇杆 右", "right", "dpad_right"),
    act("y", Some(BIT_Y), "Btn 1 (LP)", "键 1 (轻拳)", "u", "west"),
    act("x", Some(BIT_X), "Btn 2 (MP)", "键 2 (中拳)", "i", "north"),
    act("l", Some(BIT_L), "Btn 3 (HP)", "键 3 (重拳)", "o", "r1"),
    act("b", Some(BIT_B), "Btn 4 (LK)", "键 4 (轻脚)", "j", "south"),
    act("a", Some(BIT_A), "Btn 5 (MK)", "键 5 (中脚)", "k", "east"),
    act("r", Some(BIT_R), "Btn 6 (HK)", "键 6 (重脚)", "l", "r2"),
    act("start", Some(BIT_START), "Start (1P)", "开始 1P", "enter", "start"),
    act("select", Some(BIT_SELECT), "Coin", "投币 Coin", "backspace", "select"),
    act("l2", Some(BIT_L2), "Service", "服务 / Service", "9", "l1"),
    act("r2", Some(BIT_R2), "Test Switch", "机台测试 Test", "0", "l2"),
];

const ARCADE_ALIASES: &[(&str, &str)] = &[
    ("w", "up"),
    ("s", "down"),
    ("a", "left"),
    ("d", "right"),
    ("1", "start"),
    ("5", "select"),
    ("z", "b"),
];

const JAVA_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "Up / Key 2", "方向 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "Down / Key 8", "方向 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "Left / Key 4", "方向 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "Right / Key 6", "方向 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "OK / Fire (Key 5)", "确认 / 开火", "j", "south"),
    act("a", Some(BIT_A), "Action / * Key", "辅助动作", "k", "east"),
    act("l", Some(BIT_L), "Soft Left", "左软键", "q", "l1"),
    act("r", Some(BIT_R), "Soft Right", "右软键", "e", "r1"),
    act("start", Some(BIT_START), "Start / #", "# 号键 / 确认", "enter", "start"),
    act("select", Some(BIT_SELECT), "* Key", "* 号键", "backspace", "select"),
];

const FLASH_ACTIONS: &[ActionSpec] = &[
    act("up", Some(BIT_UP), "Arrow Up", "方向 上", "up", "dpad_up"),
    act("down", Some(BIT_DOWN), "Arrow Down", "方向 下", "down", "dpad_down"),
    act("left", Some(BIT_LEFT), "Arrow Left", "方向 左", "left", "dpad_left"),
    act("right", Some(BIT_RIGHT), "Arrow Right", "方向 右", "right", "dpad_right"),
    act("b", Some(BIT_B), "Space / Primary", "主动作 / 空格", "space", "south"),
    act("a", Some(BIT_A), "Secondary (Z)", "次动作 (Z)", "z", "east"),
    act("y", Some(BIT_Y), "Aux 1 (X)", "辅助动作 1 (X)", "x", "west"),
    act("x", Some(BIT_X), "Aux 2 (C)", "辅助动作 2 (C)", "c", "north"),
    act("l", Some(BIT_L), "Aux 3 (A)", "辅助键 A (L1)", "a", "l1"),
    act("r", Some(BIT_R), "Aux 4 (S)", "辅助键 S (R1)", "s", "r1"),
    act("start", Some(BIT_START), "Enter / Start", "Enter / 开始", "enter", "start"),
    act("select", Some(BIT_SELECT), "Pause (P)", "暂停键 (P)", "p", "select"),
];

pub const CORE_INPUT_PROFILES: &[CoreInputProfile] = &[
    CoreInputProfile {
        scope: SCOPE_UI,
        layout: CorePadLayout::UiNav,
        actions: UI_ACTIONS,
        key_aliases: UI_ALIASES,
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Desktop UI, navigation bar, tabs & quick menu bindings",
        summary_zh: "前端界面导航、翻页与菜单操作快捷键（与所有游戏核心完全独立）",
    },
    CoreInputProfile {
        scope: "nes",
        layout: CorePadLayout::Dpad2Btn,
        actions: NES_ACTIONS,
        key_aliases: WASD_2BTN_ALIASES,
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "NES classic 2-button layout (B=South, A=East · Left Stick & WASD ready)",
        summary_zh: "FC / NES 经典双键布局（B=南键，A=东键；手柄左摇杆/十字键与 WASD/方向键均可用）",
    },
    CoreInputProfile {
        scope: "gb",
        layout: CorePadLayout::Dpad2Btn,
        actions: NES_ACTIONS,
        key_aliases: WASD_2BTN_ALIASES,
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Game Boy / Color 2-button layout (supports cartridge rumble)",
        summary_zh: "GB / GBC 掌机双键布局（支持震动卡带游戏与手柄左摇杆方向）",
    },
    CoreInputProfile {
        scope: "snes",
        layout: CorePadLayout::Dpad4Btn,
        actions: SNES_ACTIONS,
        key_aliases: WASD_2BTN_ALIASES,
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Super Nintendo diamond ABXY + L/R (Left Stick & WASD ready)",
        summary_zh: "SFC / SNES 任天堂菱形 ABXY + L/R 肩键布局（左摇杆与 WASD 双可用）",
    },
    CoreInputProfile {
        scope: "gba",
        layout: CorePadLayout::Dpad4Btn,
        actions: GBA_ACTIONS,
        key_aliases: WASD_2BTN_ALIASES,
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: true,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "GBA A/B + L/R triggers with tilt sensor & cartridge rumble",
        summary_zh: "GBA 布局（支持瓦力欧旋转/重力感应体感与卡带震动）",
    },
    CoreInputProfile {
        scope: "nds",
        layout: CorePadLayout::DualScreen,
        actions: NDS_ACTIONS,
        key_aliases: WASD_2BTN_ALIASES,
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: true,
        supports_touch: true,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "NDS ABXY + L/R + Screen Swap (L2), Mic/Lid (R2) & Stylus Touch",
        summary_zh: "NDS 双屏布局（L2 快捷切屏，R2 麦克风吹气/合盖，支持下屏触控）",
    },
    CoreInputProfile {
        scope: "3ds",
        layout: CorePadLayout::DualScreen,
        actions: THREEDS_ACTIONS,
        key_aliases: &[("z", "a"), ("x", "b")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: true,
        supports_touch: true,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "3DS · WASD Circle Pad, Arrows C-Stick, TFGH D-Pad, ZL/ZR, Touch & Gyro",
        summary_zh: "3DS · WASD 类比滑杆，方向键 C 摇杆，TFGH 十字键；支持 ZL/ZR、L3 切屏与体感",
    },
    CoreInputProfile {
        scope: "n64",
        layout: CorePadLayout::N64,
        actions: N64_ACTIONS,
        key_aliases: &[("1", "l2"), ("z", "b"), ("x", "y")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: true,
        supports_rumble: true,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "N64 · WASD Control Stick, Arrows/R-Stick C-Buttons, Space/L2 Z Trigger",
        summary_zh: "N64 · WASD 摇杆移动，方向键/右摇杆控制 C 键，空格/L2 为 Z 扳机，支持震动包",
    },
    CoreInputProfile {
        scope: "gc",
        layout: CorePadLayout::GameCube,
        actions: GC_ACTIONS,
        key_aliases: &[("z", "b"), ("x", "y")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "GameCube · WASD Stick, Arrows C-Stick, TFGH D-Pad, Z (R1) & Analog L/R",
        summary_zh: "NGC · WASD 左摇杆，方向键 C 摇杆，TFGH 十字键；绿 A 红 B、Z 键 (R1) 与模拟扳机",
    },
    CoreInputProfile {
        scope: "wiiu",
        layout: CorePadLayout::ModernDual,
        actions: WIIU_ACTIONS,
        key_aliases: &[("z", "a"), ("x", "b")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: true,
        supports_touch: true,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Wii U · WASD moves (LS), Arrows look (RS), TFGH D-pad. Supports motion & touch.",
        summary_zh: "Wii U · WASD 左摇杆移动，方向键右摇杆转视角，TFGH 十字键独立操作。支持体感与触控。",
    },
    CoreInputProfile {
        scope: "megadrive",
        layout: CorePadLayout::Sega6Btn,
        actions: SEGA_MD_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Mega Drive / Genesis 6-button (J/K/L = A/B/C, U/I/O = X/Y/Z)",
        summary_zh: "世嘉 MD 六键布局（键盘 J/K/L=A/B/C、U/I/O=X/Y/Z；手柄 West/South/East=A/B/C）",
    },
    CoreInputProfile {
        scope: "segacd",
        layout: CorePadLayout::Sega6Btn,
        actions: SEGA_MD_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Sega CD 6-button layout (J/K/L = A/B/C, U/I/O = X/Y/Z)",
        summary_zh: "Sega CD 六键布局（J/K/L = A/B/C，U/I/O = X/Y/Z + Mode）",
    },
    CoreInputProfile {
        scope: "32x",
        layout: CorePadLayout::Sega6Btn,
        actions: SEGA_MD_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Sega 32X 6-button layout (J/K/L = A/B/C, U/I/O = X/Y/Z)",
        summary_zh: "Sega 32X 六键布局（J/K/L = A/B/C，U/I/O = X/Y/Z）",
    },
    CoreInputProfile {
        scope: "saturn",
        layout: CorePadLayout::Sega6Btn,
        actions: SATURN_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Sega Saturn 6-Button (J/K/L + U/I/O) + Q/E L/R triggers & 3D Pad",
        summary_zh: "世嘉土星 Saturn 六键（J/K/L + U/I/O）+ Q/E 扳机 + 3D 模拟摇杆布局",
    },
    CoreInputProfile {
        scope: "dreamcast",
        layout: CorePadLayout::ModernDual,
        actions: DREAMCAST_ACTIONS,
        key_aliases: &[("z", "b"), ("x", "a")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Dreamcast · WASD Analog Stick, Arrows D-Pad, Q/E Analog L/R & Rumble",
        summary_zh: "Dreamcast · WASD 模拟摇杆，方向键十字键，Q/E 模拟扳机与震动包",
    },
    CoreInputProfile {
        scope: "sms",
        layout: CorePadLayout::Dpad2Btn,
        actions: SMS_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Master System 2-button + Pause",
        summary_zh: "Master System 双键与 Pause 布局",
    },
    CoreInputProfile {
        scope: "gg",
        layout: CorePadLayout::Dpad2Btn,
        actions: SMS_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Game Gear 2-button + Start",
        summary_zh: "Game Gear 双键与 Start 布局",
    },
    CoreInputProfile {
        scope: "pce",
        layout: CorePadLayout::Sega6Btn,
        actions: PCE_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "PC Engine 2/6-button (J/K/L = I–III, U/I/O = IV–VI + Run/Select)",
        summary_zh: "PC Engine 2/6 键（J/K/L = I–III，U/I/O = IV–VI + Run/Select）",
    },
    CoreInputProfile {
        scope: "pcfx",
        layout: CorePadLayout::Sega6Btn,
        actions: PCE_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "PC-FX 6-button (J/K/L = I–III, U/I/O = IV–VI + Run/Select)",
        summary_zh: "PC-FX 六键布局（J/K/L = I–III，U/I/O = IV–VI）",
    },
    CoreInputProfile {
        scope: "ps1",
        layout: CorePadLayout::PlayStation,
        actions: PS_DUALSHOCK_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "PlayStation DualShock (×/○/□/△, L1/R1/L2/R2/L3/R3, Dual Analog & Rumble)",
        summary_zh: "PS1 DualShock 布局（支持 ×/○ 键互换与双摇杆/震动反馈）",
    },
    CoreInputProfile {
        scope: "ps2",
        layout: CorePadLayout::PlayStation,
        actions: PS2_DUALSHOCK_ACTIONS,
        key_aliases: &[("z", "b"), ("x", "a")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "PS2 · WASD Left Stick, Arrows Right Stick, TFGH D-Pad, DualShock 2 & Rumble",
        summary_zh: "PS2 · WASD 左摇杆移动，方向键右摇杆视角，TFGH 十字键，支持完整双摇杆与震动",
    },
    CoreInputProfile {
        scope: "psp",
        layout: CorePadLayout::PlayStation,
        actions: PSP_ACTIONS,
        key_aliases: &[("z", "b"), ("x", "a")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "PSP · WASD Analog Nub, Arrows D-Pad, J/K/U/I ×/○/□/△ + Q/E L/R",
        summary_zh: "PSP · WASD 类比摇杆移动，方向键独立十字键，J/K/U/I 为 ×/○/□/△ + Q/E 肩键",
    },
    CoreInputProfile {
        scope: "psv",
        layout: CorePadLayout::PlayStation,
        actions: PSV_ACTIONS,
        key_aliases: &[("z", "b"), ("x", "a")],
        has_analog_sticks: true,
        right_stick_as_c_buttons: false,
        supports_rumble: true,
        supports_motion: true,
        supports_touch: true,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: true,
        summary_en: "PS Vita · WASD Left Stick, Arrows Right Stick, TFGH D-Pad, Touch & Gyro",
        summary_zh: "PS Vita · WASD 左摇杆，方向键右摇杆，TFGH 十字键；支持前后双触控与六轴体感",
    },
    CoreInputProfile {
        scope: "arcade",
        layout: CorePadLayout::Arcade6Btn,
        actions: ARCADE_ACTIONS,
        key_aliases: ARCADE_ALIASES,
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Arcade 6-Btn: Keys U/I/O + J/K/L, Pad X/Y/RB + A/B/RT · Coin (5) · Start (1/Enter)",
        summary_zh: "街机 6 键格斗布局：键盘 U/I/O 三拳 + J/K/L 三脚，手柄 X/Y/RB + A/B/RT，5 投币 / 1 开始",
    },
    CoreInputProfile {
        scope: "atari2600",
        layout: CorePadLayout::Dpad2Btn,
        actions: ATARI_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right"), ("j", "b"), ("z", "b")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Atari 2600 Joystick + Fire (Space/J) + Reset/Select",
        summary_zh: "Atari 2600 单键摇杆 + 开火 (空格/J) + Reset/Select",
    },
    CoreInputProfile {
        scope: "wonderswan",
        layout: CorePadLayout::Dpad4Btn,
        actions: WONDERSWAN_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "WonderSwan X-Pad + A/B + Y1–Y4",
        summary_zh: "WonderSwan X 十字 + A/B + Y1–Y4 布局",
    },
    CoreInputProfile {
        scope: "ngp",
        layout: CorePadLayout::Dpad2Btn,
        actions: NGP_ACTIONS,
        key_aliases: &[("w", "up"), ("s", "down"), ("a", "left"), ("d", "right")],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: false,
        supports_keyboard_callback: false,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "Neo Geo Pocket A/B + Option",
        summary_zh: "Neo Geo Pocket A/B + Option 微动布局",
    },
    CoreInputProfile {
        scope: "flash",
        layout: CorePadLayout::MobileWeb,
        actions: FLASH_ACTIONS,
        key_aliases: &[],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: true,
        supports_keyboard_callback: true,
        default_keyboard_passthrough: true,
        supports_psv_rear_touch: false,
        summary_en: "Flash · Direct PC Keyboard ON by default (Shift/Ctrl/Alt/F1–F12) + Mouse + Gamepad-to-Key",
        summary_zh: "Flash · 默认开启键盘直连（全键盘原生直通 + 鼠标），手柄自动转为 Flash 按键（Esc 暂停）",
    },
    CoreInputProfile {
        scope: "java",
        layout: CorePadLayout::MobileWeb,
        actions: JAVA_ACTIONS,
        key_aliases: &[],
        has_analog_sticks: false,
        right_stick_as_c_buttons: false,
        supports_rumble: false,
        supports_motion: false,
        supports_touch: true,
        supports_keyboard_callback: true,
        default_keyboard_passthrough: false,
        supports_psv_rear_touch: false,
        summary_en: "J2ME Phone Keypad (0–9 pass-through) + SoftLeft/Right + OK",
        summary_zh: "J2ME 手机键盘（0–9 数字直通，Q/E 左右软键，Enter/J 确定）",
    },
];

pub fn core_profile(scope: &str) -> &'static CoreInputProfile {
    let lower = scope.trim().to_ascii_lowercase();
    CORE_INPUT_PROFILES
        .iter()
        .find(|p| p.scope == lower)
        .unwrap_or(&CORE_INPUT_PROFILES[1]) // fallback nes profile
}

pub fn default_keyboard_passthrough(scope: &str) -> bool {
    core_profile(scope).default_keyboard_passthrough
}

pub fn scope_actions(scope: &str) -> &'static [ActionSpec] {
    core_profile(scope).actions
}

/// 所有作用域顺序：`ui` 置顶，随后全部 28 个核心作用域。
pub fn all_scope_ids() -> Vec<&'static str> {
    CORE_INPUT_PROFILES.iter().map(|p| p.scope).collect()
}

/// 判断传入物理键名是否为当前核心自定义或默认映射（不再做跨核心全局继承）。
pub fn resolve_scope_bit(
    scope: &str,
    key: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<u8> {
    if scope == SCOPE_UI {
        return None;
    }
    let profile = core_profile(scope);
    for spec in profile.actions {
        let Some(bit) = spec.bit else { continue };
        let eff = overrides
            .get(spec.action)
            .map_or(spec.default_key, String::as_str);
        if eff.eq_ignore_ascii_case(key) {
            return Some(bit);
        }
    }
    // 次要默认别名：仅在该动作未被自定义覆盖时生效
    for (alias, target_action) in profile.key_aliases {
        if alias.eq_ignore_ascii_case(key) && !overrides.contains_key(*target_action) {
            if let Some(bit) = profile
                .actions
                .iter()
                .find(|s| s.action == *target_action)
                .and_then(|s| s.bit)
            {
                return Some(bit);
            }
        }
    }
    None
}

/// 低 16 位是 RetroPad 数字键。高 8 位只在前端表示两支摇杆各四个方向，
/// 顺序为左、右、上、下，生成 ControllerInput 时转换为独立的有符号轴。
pub(crate) fn keyboard_mask(scope: &str, key: &str, overrides: &BTreeMap<String, String>) -> u32 {
    if let Some(bit) = resolve_scope_bit(scope, key, overrides) {
        return 1 << bit;
    }
    if scope == SCOPE_UI {
        return 0;
    }
    let profile = core_profile(scope);
    for spec in profile.actions.iter().filter(|s| s.bit.is_none()) {
        let bound = overrides
            .get(spec.action)
            .map_or(spec.default_key, String::as_str);
        if bound.eq_ignore_ascii_case(key) {
            return match spec.action {
                "ls_left" => 1 << 16,
                "ls_right" => 1 << 17,
                "ls_up" => 1 << 18,
                "ls_down" => 1 << 19,
                "rs_left" => 1 << 20,
                "rs_right" => 1 << 21,
                "rs_up" => 1 << 22,
                "rs_down" => 1 << 23,
                _ => 0,
            };
        }
    }
    0
}

/// Flash 手柄/虚拟按键转键盘事件：将 RetroPad 位索引映射为当前 `flash` 配置的目标键盘键名。
pub fn flash_key_for_bit(bit: u8, key_overrides: &BTreeMap<String, String>) -> Option<String> {
    FLASH_ACTIONS
        .iter()
        .find(|spec| spec.bit == Some(bit))
        .map(|spec| {
            key_overrides
                .get(spec.action)
                .map(String::as_str)
                .unwrap_or(spec.default_key)
                .to_ascii_lowercase()
        })
}

/// 当用户显式关闭 Flash 键盘直连时，按 `FLASH_ACTIONS` 自定义键位将物理按键翻译为规范 Flash 目标键。
pub fn resolve_flash_mapped_key(
    key: &str,
    key_overrides: &BTreeMap<String, String>,
) -> Option<&'static str> {
    for spec in FLASH_ACTIONS {
        let eff = key_overrides
            .get(spec.action)
            .map_or(spec.default_key, String::as_str);
        if eff.eq_ignore_ascii_case(key) {
            return Some(spec.default_key);
        }
    }
    None
}

/// 在 UI 作用域下将按键解析为导航动作名（`"up"`, `"confirm"`, `"back"`, ...）。
pub fn resolve_ui_key_action(
    key: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<&'static str> {
    let profile = core_profile(SCOPE_UI);
    for spec in profile.actions {
        let eff = overrides
            .get(spec.action)
            .map_or(spec.default_key, String::as_str);
        if eff.eq_ignore_ascii_case(key) {
            return Some(ui_nav_token(spec.action));
        }
    }
    for (alias, target_action) in profile.key_aliases {
        if alias.eq_ignore_ascii_case(key) && !overrides.contains_key(*target_action) {
            return Some(ui_nav_token(target_action));
        }
    }
    None
}

/// 在 UI 作用域下将实体手柄按键编码解析为导航动作名。
pub fn resolve_ui_pad_action(
    button_code: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<&'static str> {
    let profile = core_profile(SCOPE_UI);
    for spec in profile.actions {
        let eff = overrides
            .get(spec.action)
            .map_or(spec.default_pad, String::as_str);
        if !eff.is_empty() && eff.eq_ignore_ascii_case(button_code) {
            return Some(ui_nav_token(spec.action));
        }
    }
    None
}

pub fn ui_nav_token(action: &str) -> &'static str {
    match action {
        "up" => "up",
        "down" => "down",
        "left" => "left",
        "right" => "right",
        "a" => "confirm",
        "b" => "back",
        "x" => "secondary",
        "y" => "tertiary",
        "l" => "shoulder-left",
        "r" => "shoulder-right",
        "l2" => "trigger-left",
        "r2" => "trigger-right",
        "start" => "menu",
        "select" => "search",
        _ => "",
    }
}

/// 按规范物理键位码返回唯一的原始物理掩码位（`0..16`）。
pub fn canonical_pad_bit(code: &str) -> Option<u8> {
    // 默认值和已保存的规范码直接匹配，避免轮询时为每个动作分配字符串。
    let code = code.trim();
    let lower;
    let code = if code.bytes().any(|b| b.is_ascii_uppercase()) {
        lower = code.to_ascii_lowercase();
        lower.as_str()
    } else {
        code
    };
    match code {
        "dpad_up" => Some(BIT_UP),
        "dpad_down" => Some(BIT_DOWN),
        "dpad_left" => Some(BIT_LEFT),
        "dpad_right" => Some(BIT_RIGHT),
        "south" => Some(BIT_A),
        "east" => Some(BIT_B),
        "west" => Some(BIT_Y),
        "north" => Some(BIT_X),
        "l1" => Some(BIT_L),
        "r1" => Some(BIT_R),
        "l2" => Some(BIT_L2),
        "r2" => Some(BIT_R2),
        "l3" => Some(BIT_L3),
        "r3" => Some(BIT_R3),
        "start" => Some(BIT_START),
        "select" => Some(BIT_SELECT),
        _ => None,
    }
}

/// 从物理按键原始掩码 + 当前作用域自定义表计算输出给 Libretro 核心的 16 位 Joypad 状态。
pub fn resolve_scope_gamepad_bits(
    scope: &str,
    raw_physical_mask: u16,
    overrides: &BTreeMap<String, String>,
) -> u16 {
    if raw_physical_mask == 0 || scope == SCOPE_UI {
        return 0;
    }
    let profile = core_profile(scope);
    let mut out = 0u16;
    for spec in profile.actions {
        let Some(target_bit) = spec.bit else { continue };
        let eff_code = overrides
            .get(spec.action)
            .map(String::as_str)
            .unwrap_or(spec.default_pad);
        if let Some(phys_bit) = canonical_pad_bit(eff_code) {
            if (raw_physical_mask & (1u16 << phys_bit)) != 0 {
                out |= 1u16 << target_bit;
            }
        }
    }
    out
}

/// 获取某个作用域完整的默认键位覆盖表（供重置/查看）。
pub fn default_key_map(scope: &str) -> BTreeMap<String, String> {
    scope_actions(scope)
        .iter()
        .map(|s| (s.action.to_owned(), s.default_key.to_owned()))
        .collect()
}

pub fn default_pad_map(scope: &str) -> BTreeMap<String, String> {
    scope_actions(scope)
        .iter()
        .filter(|s| !s.default_pad.is_empty())
        .map(|s| (s.action.to_owned(), s.default_pad.to_owned()))
        .collect()
}

/// 兼容旧签名：从作用域表按动作查找，不再继承所谓“全局游戏默认”。
pub fn resolve_bit(
    platform: &str,
    key: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<u8> {
    let scope = if platform.trim().is_empty() {
        "snes"
    } else {
        platform
    };
    resolve_scope_bit(scope, key, overrides)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn covers_ui_and_all_28_platforms_with_distinct_defaults() {
        let ids = all_scope_ids();
        assert_eq!(ids.len(), 29);
        assert_eq!(ids[0], SCOPE_UI);
        for profile in retrobox_domain::platform::PROFILES {
            let p = core_profile(profile.id);
            assert_eq!(p.scope, profile.id, "missing profile for {}", profile.id);
            assert!(!p.actions.is_empty(), "{} actions must not be empty", profile.id);
        }
        // Every single profile must have zero duplicate default keys or default gamepad buttons.
        for p in CORE_INPUT_PROFILES {
            let mut keys = HashSet::new();
            let mut pads = HashSet::new();
            for spec in p.actions {
                assert!(
                    keys.insert(spec.default_key.to_ascii_lowercase()),
                    "duplicate default_key '{}' in scope '{}'",
                    spec.default_key,
                    p.scope
                );
                if !spec.default_pad.is_empty() {
                    assert!(
                        pads.insert(spec.default_pad.to_ascii_lowercase()),
                        "duplicate default_pad '{}' in scope '{}'",
                        spec.default_pad,
                        p.scope
                    );
                }
            }
        }
    }

    #[test]
    fn flash_enables_direct_keyboard_passthrough_by_default() {
        assert!(default_keyboard_passthrough("flash"));
        assert!(core_profile("flash").supports_keyboard_callback);
        for p in CORE_INPUT_PROFILES {
            if p.scope != "flash" {
                assert!(
                    !p.default_keyboard_passthrough,
                    "{} should not enable keyboard passthrough by default",
                    p.scope
                );
            }
        }
        let empty = BTreeMap::new();
        assert_eq!(flash_key_for_bit(BIT_B, &empty).as_deref(), Some("space"));
        assert_eq!(flash_key_for_bit(BIT_A, &empty).as_deref(), Some("z"));
        assert_eq!(flash_key_for_bit(BIT_SELECT, &empty).as_deref(), Some("p"));
    }

    #[test]
    fn nintendo_playstation_sega_and_arcade_have_tailored_pad_defaults() {
        let raw_south = 1u16 << canonical_pad_bit("south").unwrap();
        let raw_east = 1u16 << canonical_pad_bit("east").unwrap();
        let raw_r1 = 1u16 << canonical_pad_bit("r1").unwrap();
        let raw_r2 = 1u16 << canonical_pad_bit("r2").unwrap();
        let empty = BTreeMap::new();

        // NES/SNES/WiiU：物理下=B (bit 0)，物理右=A (bit 8)
        assert_eq!(resolve_scope_gamepad_bits("nes", raw_south, &empty), 1 << BIT_B);
        assert_eq!(resolve_scope_gamepad_bits("nes", raw_east, &empty), 1 << BIT_A);
        assert_eq!(resolve_scope_gamepad_bits("snes", raw_south, &empty), 1 << BIT_B);

        // PS1/PSV：物理下=× (bit 0)，物理右=○ (bit 8)
        assert_eq!(resolve_scope_gamepad_bits("ps1", raw_south, &empty), 1 << BIT_B);
        assert_eq!(resolve_scope_gamepad_bits("psv", raw_east, &empty), 1 << BIT_A);

        // MegaDrive：物理西=A (Y bit 1)，物理下=B (B bit 0)，物理东=C (A bit 8)
        let raw_west = 1u16 << canonical_pad_bit("west").unwrap();
        assert_eq!(resolve_scope_gamepad_bits("megadrive", raw_west, &empty), 1 << BIT_Y);
        assert_eq!(resolve_scope_gamepad_bits("megadrive", raw_south, &empty), 1 << BIT_B);
        assert_eq!(resolve_scope_gamepad_bits("megadrive", raw_east, &empty), 1 << BIT_A);

        // Arcade 6-button fighting layout: HP=R1 (BIT_L), HK=R2 (BIT_R), keys U/I/O + J/K/L, 1=Start, 5=Coin
        assert_eq!(resolve_scope_gamepad_bits("arcade", raw_r1, &empty), 1 << BIT_L);
        assert_eq!(resolve_scope_gamepad_bits("arcade", raw_r2, &empty), 1 << BIT_R);
        assert_eq!(resolve_scope_bit("arcade", "o", &empty), Some(BIT_L));
        assert_eq!(resolve_scope_bit("arcade", "l", &empty), Some(BIT_R));
        assert_eq!(resolve_scope_bit("arcade", "1", &empty), Some(BIT_START));
        assert_eq!(resolve_scope_bit("arcade", "5", &empty), Some(BIT_SELECT));
    }

    #[test]
    fn analog_3d_consoles_drive_sticks_with_wasd_and_arrows_on_keyboard() {
        let empty = BTreeMap::new();
        for dual in ["wiiu", "3ds", "n64", "gc", "ps2", "psv"] {
            assert_eq!(keyboard_mask(dual, "w", &empty), 1 << 18, "{dual} W -> LS up");
            assert_eq!(keyboard_mask(dual, "right", &empty), 1 << 21, "{dual} Right -> RS right");
            assert_eq!(keyboard_mask(dual, "t", &empty), 1 << BIT_UP, "{dual} T -> D-Pad up");
        }
        for single in ["psp", "dreamcast"] {
            assert_eq!(keyboard_mask(single, "w", &empty), 1 << 18, "{single} W -> LS up");
            assert_eq!(keyboard_mask(single, "up", &empty), 1 << BIT_UP, "{single} Up -> D-Pad up");
        }
    }

    #[test]
    fn nes_has_no_l2_while_ps2_and_wiiu_do() {
        let empty = BTreeMap::new();
        assert_eq!(resolve_scope_bit("nes", "1", &empty), None);
        assert_eq!(resolve_scope_bit("java", "1", &empty), None);
        assert_eq!(resolve_scope_bit("ps2", "1", &empty), Some(BIT_L2));
        assert_eq!(resolve_scope_bit("wiiu", "2", &empty), Some(BIT_R2));
        assert_eq!(resolve_scope_bit("arcade", "5", &empty), Some(BIT_SELECT));
    }

    #[test]
    fn ui_scope_is_configurable_independently() {
        let mut ui_keys = BTreeMap::new();
        ui_keys.insert("a".into(), "k".into());
        assert_eq!(resolve_ui_key_action("k", &ui_keys), Some("confirm"));
        assert_eq!(resolve_ui_key_action("enter", &ui_keys), None);

        let mut ui_pad = BTreeMap::new();
        ui_pad.insert("a".into(), "east".into());
        ui_pad.insert("b".into(), "south".into());
        assert_eq!(resolve_ui_pad_action("east", &ui_pad), Some("confirm"));
        assert_eq!(resolve_ui_pad_action("south", &ui_pad), Some("back"));
    }
}
