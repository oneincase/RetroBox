//! Libretro 核心高级选项简体中文翻译表与模式化本地化器。
//!
//! 职责：
//! 1. 当上游核心未提供简体中文（`SET_CORE_OPTIONS_V2_INTL.local` / `V1_INTL.local`）
//!    或仅提供部分中文条目时，补全全平台核心选项标题、说明与选项值标签；
//! 2. 始终保留原始键名与原始值代号，不篡改传给核心 `ENV_GET_VARIABLE` 的键值；
//! 3. 支持动态多端口、多声道、金手指、DIP 开关及参数化数值标签的规则化翻译。

/// 判断文本是否已包含中日韩统一表意文字（上游已有有效中文化）。
pub(crate) fn has_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c))
}

fn translate_category_prefix(s: &str) -> String {
    let mut out = s.to_owned();
    for (en, zh) in [
        ("Core > ", "核心 > "),
        ("Interface > Logging > ", "界面 > 日志 > "),
        ("Interface > ", "界面 > "),
        ("Audio / DSP > ", "音频 / DSP > "),
        ("Audio > Devices > ", "音频 > 设备 > "),
        ("Audio > ", "音频 > "),
        ("System Configuration (GC) > ", "系统配置 (GC) > "),
        ("System Configuration > ", "系统配置 > "),
        ("System > ", "系统 > "),
        ("Graphics > Settings > ", "图形 > 设置 > "),
        ("Graphics > Enhancements > ", "图形 > 增强 > "),
        ("Graphics > Hacks > ", "图形 > 修正 > "),
        ("Graphics > Game Specific > ", "图形 > 游戏专属 > "),
        ("Video > ", "视频 > "),
        ("Emulation > ", "模拟 > "),
        ("HW Hacks > ", "硬件修正 > "),
        ("Input > Port 1 > ", "输入 > 端口 1 > "),
        ("Input > Port 2 > ", "输入 > 端口 2 > "),
        ("Input > ", "输入 > "),
        ("Patch Manager > ", "补丁管理 > "),
        ("RetroArch Core > ", "核心桥接 > "),
        ("RetroArch core > ", "核心桥接 > "),
        ("Virtual Phone Settings > ", "虚拟手机 > "),
        ("Advanced Settings > ", "高级设置 > "),
        ("WiiMote > ", "Wii 遥控器 > "),
        ("WiiMote Sideways > ", "Wii 横握遥控器 > "),
        ("WiiMote Upright > ", "Wii 竖握遥控器 > "),
        ("WiiMote IR > ", "Wii 红外体感 > "),
        ("Wiimote IR > ", "Wii 红外体感 > "),
        ("WiiMote Swing > ", "Wii 挥动体感 > "),
        ("Wiimote Swing > ", "Wii 挥动体感 > "),
        ("Wiimote (DSU) > ", "Wii DSU 体感服务器 > "),
        ("Content > ", "内容与权限 > "),
    ] {
        if out.starts_with(en) {
            out = format!("{zh}{}", &out[en.len()..]);
        }
    }
    out
}

fn dynamic_desc_zh(key: &str, desc_en: &str) -> Option<(String, &'static str)> {
    // MAME 2003-Plus 动态按 ROM 生成的 CPU 时钟选项：mame2003-plus_<rom>_cpu_clock_scale_<idx>
    if let Some(pos) = key.rfind("_cpu_clock_scale_") {
        let idx = &key[pos + "_cpu_clock_scale_".len()..];
        if let Some(paren) = desc_en.find('(') {
            let suffix = desc_en[paren..].trim();
            return Some((
                format!("CPU 时钟倍率 #{idx} {suffix}"),
                "单独超频或降频该处理器的仿真主频百分比",
            ));
        }
        return Some((
            format!("CPU #{idx} 时钟倍率"),
            "单独超频或降频该处理器的仿真主频百分比",
        ));
    }
    if let Some(rest) = key.strip_prefix("fbneo-dipswitch-") {
        let name = rest.replace('_', " ");
        return Some((format!("机台 DIP 开关 · {name}"), "设置当前街机基板的硬件跳线/投币与难度开关"));
    }
    if let Some(rest) = key.strip_prefix("fbneo-cheat-") {
        let name = rest.replace('_', " ");
        return Some((format!("金手指 · {name}"), "启用或切换游戏内置金手指作弊项"));
    }
    if let Some(rest) = key.strip_prefix("fbneo-ips-") {
        let name = rest.replace('_', " ");
        return Some((format!("IPS 补丁 · {name}"), "启用或关闭当前 ROM 对应的 IPS 改版补丁"));
    }
    if let Some(rest) = key.strip_prefix("fbneo-romdata-") {
        let name = rest.replace('_', " ");
        return Some((format!("ROM 数据 · {name}"), "配置 ROM 扩展数据替换项"));
    }
    if let Some(slot) = key.strip_prefix("fbneo-pgm2-ic-p") {
        return Some((format!("PGM2 IC 记忆卡 #{slot}"), "选择 PGM2 街机游戏使用的 IC 卡片存档"));
    }
    if let Some(ch) = key.strip_prefix("fbneo-debug-dip-1-") {
        return Some((format!("调试 DIP 开关 1-{ch}"), "仅用于核心底层调试的硬件开关位"));
    }
    if let Some(ch) = key.strip_prefix("fbneo-debug-dip-2-") {
        return Some((format!("调试 DIP 开关 2-{ch}"), "仅用于核心底层调试的硬件开关位"));
    }
    if let Some(ch) = key.strip_prefix("fbneo-debug-layer-") {
        return Some((format!("调试图层 {ch}"), "单独开关背景图层以供调试排查"));
    }
    if let Some(ch) = key.strip_prefix("fbneo-debug-sprite-") {
        return Some((format!("调试精灵层 {ch}"), "单独开关精灵图层以供调试排查"));
    }
    if let Some(ch) = key.strip_prefix("snes9x_sndchan_volume_") {
        return Some((format!("声道 {ch} 音量 (%)"), "单独调节该 SPC700 声道输出音量百分比"));
    }
    if let Some(port) = key.strip_prefix("mupen64plus-pak") {
        return Some((
            format!("玩家 {port} 扩展卡 (Pak)"),
            "选择该手柄插槽插入记忆卡、震动包或传输包",
        ));
    }
    if let Some(rest) = key.strip_prefix("pce_p") {
        if let Some((port, suffix)) = rest.split_once('_') {
            if let Ok(p) = port.parse::<u32>() {
                let btn = match suffix {
                    "turbo_I_enable" => Some("I 键"),
                    "turbo_II_enable" => Some("II 键"),
                    _ => None,
                };
                if let Some(b) = btn {
                    return Some((
                        format!("玩家 {} 连发 · {b}", p + 1),
                        "开启或关闭该按键的高速连发触发",
                    ));
                }
            }
        }
    }
    if let Some(pt) = key.strip_prefix("ppsspp_change_mac_address") {
        return Some((
            format!("联机 MAC 地址第 {pt} 位"),
            "逐位调整 PSP 虚拟网卡 MAC 地址的十六进制数值",
        ));
    }
    if let Some(pt) = key.strip_prefix("ppsspp_pro_ad_hoc_server_address") {
        return Some((
            format!("Ad Hoc 联机服务器 IP 第 {pt} 位"),
            "逐位设置 PRO Ad Hoc 联机服务器的 IPv4 地址",
        ));
    }
    if let Some(pt) = key.strip_prefix("dolphin_dsu_ip_octet") {
        return Some((
            format!("Wii DSU 体感 > 服务器 IP 第 {pt} 段"),
            "设置 DSU 体感客户端连接的主机 IPv4 分段数值",
        ));
    }
    if let Some(pt) = key.strip_prefix("gambatte_gb_link_network_server_ip_") {
        return Some((
            format!("网络联机服务器 IP 第 {pt} 位"),
            "逐位设置 GB 网络联机对端的 IPv4 地址",
        ));
    }
    if let Some(rest) = key.strip_prefix("reicast_vmu") {
        if rest.len() >= 2 {
            let slot = &rest[..1];
            let field = &rest[2..];
            let label = match field {
                "screen_display" => Some(("显示开关", "是否在游戏画面角落叠加显示该 VMU 屏幕")),
                "screen_position" => Some(("显示位置", "调整 VMU 副屏在画面中的停靠角落")),
                "screen_size_mult" => Some(("缩放尺寸", "设置 VMU 副屏的放大倍数")),
                "pixel_on_color" => Some(("前景像素颜色", "自定义 VMU 液晶点亮像素的颜色")),
                "pixel_off_color" => Some(("背景像素颜色", "自定义 VMU 液晶熄灭像素的颜色")),
                "screen_opacity" => Some(("屏幕不透明度", "调节 VMU 副屏覆盖层的不透明度")),
                _ => None,
            };
            if let Some((suffix, info)) = label {
                return Some((format!("VMU {slot} 屏幕 · {suffix}"), info));
            }
        }
    }
    if let Some(rest) = key.strip_prefix("reicast_lightgun") {
        if let Some((slot, _)) = rest.split_once('_') {
            return Some((
                format!("光枪 {slot} 准星颜色"),
                "开关或更改该玩家光枪屏幕瞄准准星颜色",
            ));
        }
    }
    if let Some((base, port)) = key.strip_prefix("pcsx2_").and_then(|r| {
        if let Some(b) = r.strip_suffix('1') {
            Some((b, "1"))
        } else if let Some(b) = r.strip_suffix('2') {
            Some((b, "2"))
        } else {
            None
        }
    }) {
        let port_label = match base {
            "axis_deadzone" => Some(("摇杆死区", "设定该端口左/右模拟摇杆中心死区比例")),
            "button_deadzone" => Some(("扳机/压感死区", "设定该端口压感按键与扳机的触发死区")),
            "axis_scale" => Some(("摇杆灵敏度", "调节该端口模拟摇杆输入缩放倍率")),
            "invert_left_stick" => Some(("反转左摇杆轴", "单独反转左摇杆的 X/Y 轴方向")),
            "invert_right_stick" => Some(("反转右摇杆轴", "单独反转右摇杆的 X/Y 轴方向")),
            "analog_combo" => Some(("模拟模式快捷键", "设置用于切换 DualShock2 模拟模式的按键组合")),
            "analog_mode" => Some(("默认开启模拟模式", "启动游戏后自动启用 DualShock2 模拟摇杆模式")),
            "enable_rumble" => Some(("手柄震动", "允许该端口控制器接收游戏力反馈震动")),
            _ => None,
        };
        if let Some((title, info)) = port_label {
            return Some((format!("输入 > 端口 {port} > {title}"), info));
        }
    }
    None
}

/// 翻译单个核心选项标题（`desc`）为简体中文；已有上游中文则优先保留。
pub(crate) fn translate_option_desc(key: &str, desc_en: &str, upstream_zh: &str) -> String {
    if has_cjk(upstream_zh) {
        return upstream_zh.to_owned();
    }
    if let Some((zh, _)) = lookup_option(key) {
        return zh.to_owned();
    }
    if let Some((dyn_zh, _)) = dynamic_desc_zh(key, desc_en) {
        return dyn_zh;
    }
    let translated = translate_category_prefix(desc_en);
    if translated != desc_en {
        return translated;
    }
    if desc_en.is_empty() {
        key.to_owned()
    } else {
        desc_en.to_owned()
    }
}

/// 翻译单个核心选项说明（`info`）为简体中文；已有上游中文则优先保留。
pub(crate) fn translate_option_info(key: &str, info_en: &str, upstream_zh: &str) -> String {
    if has_cjk(upstream_zh) {
        return upstream_zh.to_owned();
    }
    if let Some((_, info_zh)) = lookup_option(key) {
        if !info_zh.is_empty() {
            return info_zh.to_owned();
        }
    }
    if let Some((_, info_zh)) = dynamic_desc_zh(key, "") {
        return info_zh.to_owned();
    }
    if info_en.is_empty() {
        return String::new();
    }
    let lower = info_en.to_ascii_lowercase();
    if lower.contains("restart") || lower.contains("reload core") {
        return "需要重启核心后生效".to_owned();
    }
    if lower.contains("audio") || lower.contains("sound") {
        return "调节核心音频合成、滤波或声道参数".to_owned();
    }
    if lower.contains("resolution") || lower.contains("aspect") || lower.contains("overscan") {
        return "调整核心内部渲染分辨率、宽高比或裁边显示".to_owned();
    }
    if lower.contains("shader") || lower.contains("texture") || lower.contains("filter") {
        return "调节纹理过滤、着色器或画质增强方式".to_owned();
    }
    if lower.contains("overclock") || lower.contains("frameskip") || lower.contains("cpu") {
        return "调节仿真速度、跳帧策略或 CPU 运行效率".to_owned();
    }
    if lower.contains("deadzone") || lower.contains("sensitivity") || lower.contains("crosshair") {
        return "调节摇杆死区、瞄准灵敏度或准星显示参数".to_owned();
    }
    "调整此核心的高级运行参数".to_owned()
}

/// 翻译选项枚举值标签为简体中文；保留技术标识（Vulkan / OpenGL / NTSC / PAL / 分辨率等）。
pub(crate) fn translate_option_value(
    _key: &str,
    val: &str,
    label_en: &str,
    upstream_zh: &str,
) -> String {
    if has_cjk(upstream_zh) {
        return upstream_zh.to_owned();
    }
    let src = if label_en.is_empty() { val } else { label_en }.trim();
    if src.is_empty() {
        return String::new();
    }
    if let Some(&zh) = value_map().get(src) {
        return zh.to_owned();
    }
    let lower = src.to_ascii_lowercase();
    if let Some(&zh) = value_map().get(lower.as_str()) {
        return zh.to_owned();
    }
    // 模式匹配：Delay / Native 倍率 / 超频降频 / 跳帧 / Blargg 等
    if let Some(rest) = lower.strip_suffix("ms delay (default)") {
        return format!("{rest} 毫秒延迟（默认）");
    }
    if let Some(rest) = lower.strip_suffix("ms delay") {
        return format!("{rest} 毫秒延迟");
    }
    if let Some(num) = src.strip_suffix("% (Default)") {
        return format!("{num}%（默认）");
    }
    if let Some(num) = src.strip_suffix("% (Normal Speed)") {
        return format!("{num}%（正常速度）");
    }
    if let Some(num) = src.strip_suffix("% (Underclock)") {
        return format!("{num}%（降频）");
    }
    if let Some(num) = src.strip_suffix("% (Overclock)") {
        return format!("{num}%（超频）");
    }
    if let Some(rest) = src.strip_suffix(" (Default)") {
        return format!("{rest}（默认）");
    }
    if let Some(rest) = src.strip_suffix(" (Recommended)") {
        return format!("{rest}（推荐）");
    }
    if let Some(rest) = src.strip_suffix(" (default)") {
        return format!("{rest}（默认）");
    }
    if let Some(rest) = src.strip_suffix(" (blend)") {
        let base = translate_option_value(_key, rest, rest, "");
        return format!("{base}（混合）");
    }
    if let Some(rest) = src.strip_prefix("Skip rendering of ") {
        if let Some((x, y)) = rest.split_once(" frames out of ") {
            return format!("每 {y} 帧跳过 {x} 帧渲染");
        }
    }
    if let Some(prefix) = src.strip_suffix(" (Native)") {
        return format!("{prefix}（原生）");
    }
    if let Some((mult, rest)) = src.split_once("x Native (") {
        return format!("{mult}× 原生 ({rest}");
    }
    if let Some((mult, rest)) = src.split_once("x (") {
        if mult.trim().chars().all(|c| c.is_ascii_digit()) {
            return format!("{mult}× ({rest}");
        }
    }
    if let Some(rest) = lower.strip_prefix("enabled (") {
        if let Some(inner) = rest.strip_suffix(')') {
            return format!("开启 ({inner})");
        }
    }
    src.to_owned()
}

const KEYS_TSV: &str = include_str!("options_zh_keys.tsv");
const VALUES_TSV: &str = include_str!("options_zh_values.tsv");

static DESC_MAP: std::sync::OnceLock<std::collections::HashMap<&'static str, (&'static str, &'static str)>> =
    std::sync::OnceLock::new();
static VALUE_MAP: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static str>> =
    std::sync::OnceLock::new();

fn desc_map() -> &'static std::collections::HashMap<&'static str, (&'static str, &'static str)> {
    DESC_MAP.get_or_init(|| {
        KEYS_TSV
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let k = parts.next()?;
                let d = parts.next()?;
                let info = parts.next().unwrap_or("");
                Some((k, (d, info)))
            })
            .collect()
    })
}

fn value_map() -> &'static std::collections::HashMap<&'static str, &'static str> {
    VALUE_MAP.get_or_init(|| {
        VALUES_TSV
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|line| {
                let (k, v) = line.split_once('\t')?;
                Some((k, v))
            })
            .collect()
    })
}

fn lookup_option(key: &str) -> Option<(&'static str, &'static str)> {
    desc_map().get(key).copied()
}

/// 按键名字典序严格排列的全平台核心选项表：`(key, desc_zh, info_zh)`。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desc_and_value_tables_are_strictly_sorted() {
        let keys: Vec<&str> = KEYS_TSV
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split('\t').next().unwrap())
            .collect();
        assert!(!keys.is_empty());
        for pair in keys.windows(2) {
            assert!(
                pair[0] < pair[1],
                "options_zh_keys.tsv out of order or duplicate: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
        let vals: Vec<&str> = VALUES_TSV
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split('\t').next().unwrap())
            .collect();
        assert!(!vals.is_empty());
        for pair in vals.windows(2) {
            assert!(
                pair[0] < pair[1],
                "options_zh_values.tsv out of order or duplicate: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn representative_platform_keys_and_dynamic_patterns_translate_to_zh() {
        for (key, desc_en) in [
            ("citra_resolution_factor", "Resolution scale factor"),
            ("dolphin_efb_scale", "Graphics > Settings > Internal Resolution"),
            ("melonds_screen_layout", "Screen Layout"),
            ("mupen64plus-rdp-plugin", "RDP Plugin"),
            ("reicast_internal_resolution", "Internal Resolution"),
            ("pcsx2_upscale_multiplier", "Video > Internal Resolution (Restart)"),
            ("pcsx_rearmed_neon_enhancement_enable", "(GPU) Enhanced Resolution"),
            ("ppsspp_internal_resolution", "Rendering Resolution"),
            ("snes9x_mode7_hires", "HD Mode 7 Scale"),
            ("fbneo-neogeo-mode", "Neo-Geo mode"),
            ("mame2003-plus_tate_mode", "TATE Mode"),
            ("ruffle_letterbox", "Video > Letterbox"),
            ("stella2014_palette", "Color Palette"),
            ("snes9x_sndchan_volume_3", "Volume % for Sound Channel 3"),
            ("mame2003-plus_dkong_cpu_clock_scale_0", "dkong CPU Clock Scale (Z80)"),
            ("fbneo-dipswitch-Region", "Region"),
            ("reicast_vmu2_screen_display", "VMU Screen 2 Display"),
            ("pcsx2_enable_rumble2", "Input > Port 2 > Rumble"),
        ] {
            let zh = translate_option_desc(key, desc_en, "");
            assert!(has_cjk(&zh), "expected Chinese translation for {key}, got {zh}");
        }
        assert_eq!(translate_option_value("", "enabled", "enabled", ""), "开启");
        assert_eq!(translate_option_value("", "disabled", "disabled", ""), "关闭");
        assert_eq!(
            translate_option_value("", "4", "4x Native (2560x2112) for 1440p", ""),
            "4× 原生 (2560×2112 · 适合 1440p)"
        );
    }
}
