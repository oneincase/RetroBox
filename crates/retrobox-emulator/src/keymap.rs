//! 各平台核心的默认键盘键位（「逐个给平台核心做专属默认按键映射」）。
//!
//! 通用基线（所有平台）：方向键/WASD 十字键；J/Z = A（南）、K/X = B（东）、
//! U = X（西）、I = Y（北）、Q = L、E = R、回车 = Start、退格 = Select。
//! 各平台在基线之上按手柄型态补专属键：PlayStation 系与现代手柄平台有
//! L2/R2/L3/R3（数字键 1–4）；N64 的 Z 触发 = L2、C 键模式 = R2（核心
//! 默认 cbutton 映射）。J2ME / Flash 的数字与字符键不走 joypad 位，走
//! keyboard callback（`libretro::send_keyboard_event` 派发）。

/// 通用基线键位（键名小写）→ Retropad 按钮位（libretro RETRO_DEVICE_ID_JOYPAD_*）。
pub fn base_bit(key: &str) -> Option<u8> {
    Some(match key {
        "up" | "w" => 4,
        "down" | "s" => 5,
        "left" | "a" => 6,
        "right" | "d" => 7,
        "j" | "z" => 8, // A（南）
        "k" | "x" => 0, // B（东）
        "u" => 9,       // X（西）
        "i" => 1,       // Y（北）
        "q" => 10,      // L
        "e" => 11,      // R
        "enter" => 3,   // Start
        "backspace" => 2, // Select
        _ => return None,
    })
}

/// 平台专属附加键位（键名小写 → 按钮位）：只列基线没有的键。
pub fn platform_extra_keys(platform: &str) -> &'static [(&'static str, u8)] {
    match platform {
        // PlayStation 系 + 现代手柄型平台：L2/R2/L3/R3
        "ps1" | "ps2" | "psp" | "3ds" | "saturn" | "dreamcast" | "gc" | "pcfx" | "n64" => {
            &[("1", 12), ("2", 13), ("3", 14), ("4", 15)]
        }
        _ => &[],
    }
}

/// 可自定义的按键动作表（动作 id, Joypad 位, 默认主按键）。
pub const ACTION_DEFAULTS: &[(&str, u8, &str)] = &[
    ("up", 4, "up"),
    ("down", 5, "down"),
    ("left", 6, "left"),
    ("right", 7, "right"),
    ("a", 8, "j"),
    ("b", 0, "k"),
    ("x", 9, "u"),
    ("y", 1, "i"),
    ("l", 10, "q"),
    ("r", 11, "e"),
    ("start", 3, "enter"),
    ("select", 2, "backspace"),
    ("l2", 12, "1"),
    ("r2", 13, "2"),
    ("l3", 14, "3"),
    ("r3", 15, "4"),
];

/// 平台默认：该键对应的 Joypad 位（0..15）。None 表示不是手柄按键
///（仍作为 keyboard callback 事件派发给核心，如 J2ME 的数字键）。
pub fn default_bit(platform: &str, key: &str) -> Option<u8> {
    let lower = key.to_ascii_lowercase();
    if let Some(bit) = base_bit(&lower) {
        return Some(bit);
    }
    platform_extra_keys(platform)
        .iter()
        .find(|(name, _)| *name == lower)
        .map(|(_, bit)| *bit)
}

/// 带自定义键位覆盖的映射查询：`overrides` 为 `action_id -> 键名`。
pub fn resolve_bit(
    platform: &str,
    key: &str,
    overrides: &std::collections::BTreeMap<String, String>,
) -> Option<u8> {
    let lower = key.to_ascii_lowercase();
    for (action, bit, _) in ACTION_DEFAULTS {
        if let Some(bound) = overrides.get(*action) {
            if bound.eq_ignore_ascii_case(&lower) {
                return Some(*bit);
            }
        }
    }
    // 若某个默认键已被用户改绑到其他动作，则不再触发原默认动作
    if let Some(bit) = default_bit(platform, &lower) {
        let action_for_bit = ACTION_DEFAULTS
            .iter()
            .find(|(_, b, _)| *b == bit)
            .map(|(a, _, _)| *a);
        if let Some(action) = action_for_bit {
            if overrides.contains_key(action) {
                return None;
            }
        }
        return Some(bit);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_mapping_matches_history() {
        assert_eq!(default_bit("nes", "j"), Some(8));
        assert_eq!(default_bit("nes", "k"), Some(0));
        assert_eq!(default_bit("nes", "up"), Some(4));
        assert_eq!(default_bit("nes", "enter"), Some(3));
        assert_eq!(default_bit("nes", "backspace"), Some(2));
        assert_eq!(default_bit("nes", "q"), Some(10));
        assert_eq!(default_bit("nes", "1"), None);
    }

    #[test]
    fn playstation_family_gets_l2_r2() {
        for p in ["ps1", "ps2", "psp", "3ds", "saturn", "dreamcast", "gc", "n64", "pcfx"] {
            assert_eq!(default_bit(p, "1"), Some(12), "{p} L2");
            assert_eq!(default_bit(p, "2"), Some(13), "{p} R2");
            assert_eq!(default_bit(p, "3"), Some(14), "{p} L3");
            assert_eq!(default_bit(p, "4"), Some(15), "{p} R3");
        }
        // 没有 L2/R2 概念的平台不抢数字键（让 J2ME/Flash 的数字键走 keyboard callback）
        assert_eq!(default_bit("nes", "1"), None);
        assert_eq!(default_bit("java", "1"), None);
    }
}
