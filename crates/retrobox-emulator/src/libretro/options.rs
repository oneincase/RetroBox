//! 核心选项表（GET_VARIABLE / SET_CORE_OPTIONS*）与各平台图形能力配置。

use super::ffi::{
    CoreOptionDefinition, CoreOptionV2Definition, CoreOptionValue, CoreOptionsV2, Variable,
    RETRO_LANGUAGE_CHINESE_SIMPLIFIED, RETRO_LANGUAGE_ENGLISH,
};
use super::options_zh::{translate_option_desc, translate_option_info, translate_option_value};
use super::render_fit::{
    apply_selection_state, select_runtime_for_profile, FORCE_VULKAN_N64,
};
use retrobox_domain::platform::PlatformProfile;
use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

/// 核心选项元数据（供 UI 核心选项面板展示与切换，携带中英双语显示文本）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreOptionEntry {
    pub key: String,
    pub desc: String,
    pub desc_zh: String,
    pub info: String,
    pub info_zh: String,
    /// `(raw_value, label_en)`：始终以 `.0` 回传给核心 `ENV_GET_VARIABLE`。
    pub values: Vec<(String, String)>,
    /// 与 `values` 一一对应的简体中文展示标签。
    pub values_zh: Vec<String>,
    pub default_value: String,
    pub current_value: String,
}

impl CoreOptionEntry {
    pub fn display_desc(&self, is_english: bool) -> String {
        if is_english {
            if self.desc.is_empty() {
                self.key.clone()
            } else {
                self.desc.clone()
            }
        } else if !self.desc_zh.is_empty() {
            self.desc_zh.clone()
        } else if !self.desc.is_empty() {
            self.desc.clone()
        } else {
            self.key.clone()
        }
    }

    pub fn display_info(&self, is_english: bool) -> String {
        if is_english {
            self.info.clone()
        } else if !self.info_zh.is_empty() {
            self.info_zh.clone()
        } else {
            self.info.clone()
        }
    }

    pub fn display_value_label(&self, raw_value: &str, is_english: bool) -> String {
        let Some(idx) = self.values.iter().position(|(val, _)| val == raw_value) else {
            return if is_english {
                raw_value.to_owned()
            } else {
                translate_option_value(&self.key, raw_value, raw_value, "")
            };
        };
        let label_en = &self.values[idx].1;
        if is_english {
            if label_en.is_empty() {
                raw_value.to_owned()
            } else {
                label_en.clone()
            }
        } else if let Some(zh) = self.values_zh.get(idx).filter(|s| !s.is_empty()) {
            zh.clone()
        } else if !label_en.is_empty() {
            translate_option_value(&self.key, raw_value, label_en, "")
        } else {
            translate_option_value(&self.key, raw_value, raw_value, "")
        }
    }

    pub fn display_choices(&self, is_english: bool) -> Vec<String> {
        (0..self.values.len())
            .map(|i| self.display_value_label(&self.values[i].0, is_english))
            .collect()
    }
}

/// 设置核心请求 `ENV_GET_LANGUAGE` 时回答英语或简体中文（默认简体中文）。
pub fn set_core_language_english(is_english: bool) {
    super::context::session()
        .core_language_english
        .store(is_english, Ordering::Relaxed);
}

pub fn core_language_is_english() -> bool {
    super::context::session()
        .core_language_english
        .load(Ordering::Relaxed)
}

pub(super) fn retro_language_id() -> u32 {
    if core_language_is_english() {
        RETRO_LANGUAGE_ENGLISH
    } else {
        RETRO_LANGUAGE_CHINESE_SIMPLIFIED
    }
}

fn option_defs() -> &'static Mutex<Vec<CoreOptionEntry>> {
    &super::context::session().core_option_defs
}

pub(super) fn options() -> &'static Mutex<HashMap<String, CString>> {
    &super::context::session().core_options
}

pub(super) fn three_ds_vulkan_from_env(value: Option<&str>) -> bool {
    match value {
        Some(v) if !v.trim().is_empty() => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "opengl" | "gl" | "off" | "0" | "false"
        ),
        _ => true,
    }
}

/// 3DS 是否倾向走 Vulkan 后端（默认优先 Vulkan；可用 `RETROBOX_3DS_BACKEND=opengl` 关闭）。
pub fn three_ds_vulkan_requested() -> bool {
    three_ds_vulkan_from_env(std::env::var("RETROBOX_3DS_BACKEND").ok().as_deref())
}

/// 写入单个选项默认值并记录元数据定义；已存在的键（平台预置或用户设置）不被覆盖。
/// 指针立即复制为拥有字符串，核心内存可能在注册后被移动。
fn record_core_option_localized(
    key: &str,
    desc: String,
    desc_upstream_zh: String,
    info: String,
    info_upstream_zh: String,
    choices: Vec<(String, String)>,
    choices_upstream_zh: HashMap<String, String>,
    default_str: &str,
) {
    let current = {
        let mut map = options().lock().unwrap();
        // A pack update may remove a previously saved preset.
        if key.starts_with("cemu_zgp_") && map.get(key).is_some_and(|v| {
            !choices.iter().any(|(raw, _)| raw.as_bytes() == v.as_bytes())
        }) {
            map.remove(key);
        }
        if !map.contains_key(key) {
            if let Ok(value) = CString::new(default_str) {
                map.insert(key.to_owned(), value);
            }
            default_str.to_owned()
        } else {
            map.get(key)
                .map(|v| v.to_string_lossy().into_owned())
                .unwrap_or_else(|| default_str.to_owned())
        }
    };
    let desc_zh = translate_option_desc(key, &desc, &desc_upstream_zh);
    let info_zh = translate_option_info(key, &info, &info_upstream_zh);
    let values_zh = choices
        .iter()
        .map(|(val, lbl_en)| {
            let up = choices_upstream_zh.get(val).map(String::as_str).unwrap_or("");
            translate_option_value(key, val, lbl_en, up)
        })
        .collect();
    let mut defs = option_defs().lock().unwrap();
    if !defs.iter().any(|d| d.key == key) {
        defs.push(CoreOptionEntry {
            key: key.to_owned(),
            desc,
            desc_zh,
            info,
            info_zh,
            values: choices,
            values_zh,
            default_value: default_str.to_owned(),
            current_value: current,
        });
    }
}

fn record_core_option(
    key: &str,
    desc: String,
    info: String,
    choices: Vec<(String, String)>,
    default_str: &str,
) {
    record_core_option_localized(
        key,
        desc,
        String::new(),
        info,
        String::new(),
        choices,
        HashMap::new(),
        default_str,
    );
}

unsafe fn opt_cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr)
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

unsafe fn parse_values(values: &[CoreOptionValue]) -> Vec<(String, String)> {
    let mut choices = Vec::new();
    for item in values {
        if item.value.is_null() {
            break;
        }
        if let Ok(val) = CStr::from_ptr(item.value).to_str() {
            let lbl = if !item.label.is_null() {
                CStr::from_ptr(item.label).to_str().unwrap_or(val)
            } else {
                val
            };
            choices.push((val.to_owned(), lbl.to_owned()));
        }
    }
    choices
}

unsafe fn store_single_option_localized(
    key: *const c_char,
    desc: *const c_char,
    desc_alt: *const c_char,
    category: *const c_char,
    info: *const c_char,
    info_alt: *const c_char,
    values: &[CoreOptionValue],
    default: *const c_char,
    local: Option<&(String, String, HashMap<String, String>)>,
) {
    if key.is_null() || default.is_null() {
        return;
    }
    let (Ok(key), Ok(default_str)) = (
        CStr::from_ptr(key).to_str(),
        CStr::from_ptr(default).to_str(),
    ) else {
        return;
    };
    let desc_str = opt_cstr(desc)
        .or_else(|| opt_cstr(desc_alt))
        .unwrap_or_else(|| key.to_owned());
    let info_str = opt_cstr(info)
        .or_else(|| opt_cstr(info_alt))
        .unwrap_or_default();
    let cheat = key.starts_with("cemu_zgp_") && opt_cstr(category).as_deref() == Some("cheats");
    let choices = parse_values(values);
    let (desc_up, info_up, val_up) = match local {
        Some((d, i, v)) => (d.clone(), i.clone(), v.clone()),
        None => (String::new(), String::new(), HashMap::new()),
    };
    let (desc_str, desc_up) = if cheat {
        let zh = if desc_up.is_empty() { &desc_str } else { &desc_up };
        (format!("[Cheat] {desc_str}"), format!("[金手指] {zh}"))
    } else {
        (desc_str, desc_up)
    };
    record_core_option_localized(
        key,
        desc_str,
        desc_up,
        info_str,
        info_up,
        choices,
        val_up,
        default_str,
    );
}

pub(super) fn parse_v0_variable_spec(
    key: &str,
    spec: &str,
) -> Option<(String, Vec<(String, String)>, String)> {
    let (desc_raw, rest) = spec.split_once(';')?;
    let choices: Vec<(String, String)> = rest
        .trim()
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| (s.to_owned(), s.to_owned()))
        .collect();
    let default_str = choices.first()?.0.clone();
    let desc = match desc_raw.trim() {
        "" => key.to_owned(),
        d => d.to_owned(),
    };
    Some((desc, choices, default_str))
}

/// 遍历旧版 V0 `retro_variable` 选项数组（`SET_VARIABLES = 16`），解析
/// `"描述; 选项1|选项2|..."` 写入默认值与元数据（Citra 等核心使用该版本）。
pub(super) unsafe fn store_v0_variables(mut vars: *const Variable) -> bool {
    loop {
        let key_ptr = (*vars).key;
        if key_ptr.is_null() {
            break;
        }
        let val_ptr = (*vars).value;
        if !val_ptr.is_null() {
            if let (Ok(key), Ok(spec)) = (
                CStr::from_ptr(key_ptr).to_str(),
                CStr::from_ptr(val_ptr).to_str(),
            ) {
                if let Some((desc, choices, default_str)) = parse_v0_variable_spec(key, spec) {
                    record_core_option(key, desc, String::new(), choices, &default_str);
                }
            }
        }
        vars = vars.add(1);
    }
    true
}

/// 遍历 V2 选项定义数组（以 NULL key 结束），存下默认值与元数据（支持 desc_categorized）。
pub(super) unsafe fn store_v2_option_defaults(definitions: *const CoreOptionV2Definition) -> bool {
    store_v2_intl_defaults(definitions, std::ptr::null())
}

/// 合并 V2_INTL 的 `us` 与 `local`（若存在）定义，优先保留 `local` 的上游中文并补齐空字段。
pub(super) unsafe fn store_v2_intl_defaults(
    mut us_defs: *const CoreOptionV2Definition,
    local: *const CoreOptionsV2,
) -> bool {
    let mut local_map: HashMap<String, (String, String, HashMap<String, String>)> = HashMap::new();
    if !local.is_null() && !(*local).definitions.is_null() {
        let mut ldefs = (*local).definitions;
        while !(*ldefs).key.is_null() {
            if let Ok(k) = CStr::from_ptr((*ldefs).key).to_str() {
                let d = opt_cstr((*ldefs).desc)
                    .or_else(|| opt_cstr((*ldefs).desc_categorized))
                    .unwrap_or_default();
                let i = opt_cstr((*ldefs).info)
                    .or_else(|| opt_cstr((*ldefs).info_categorized))
                    .unwrap_or_default();
                let v: HashMap<String, String> = parse_values(&(*ldefs).values).into_iter().collect();
                local_map.insert(k.to_owned(), (d, i, v));
            }
            ldefs = ldefs.add(1);
        }
    }
    loop {
        let key = (*us_defs).key;
        if key.is_null() {
            break;
        }
        let local_entry = CStr::from_ptr(key)
            .to_str()
            .ok()
            .and_then(|k| local_map.get(k));
        store_single_option_localized(
            key,
            (*us_defs).desc,
            (*us_defs).desc_categorized,
            (*us_defs).category_key,
            (*us_defs).info,
            (*us_defs).info_categorized,
            &(*us_defs).values,
            (*us_defs).default_value,
            local_entry,
        );
        us_defs = us_defs.add(1);
    }
    true
}

/// 遍历 V1 选项定义数组。
pub(super) unsafe fn store_v1_option_defaults(definitions: *const CoreOptionDefinition) -> bool {
    store_v1_intl_defaults(definitions, std::ptr::null())
}

/// 合并 V1_INTL 的 `us` 与 `local`（若存在）定义。
pub(super) unsafe fn store_v1_intl_defaults(
    mut us_defs: *const CoreOptionDefinition,
    local_defs: *const CoreOptionDefinition,
) -> bool {
    let mut local_map: HashMap<String, (String, String, HashMap<String, String>)> = HashMap::new();
    if !local_defs.is_null() {
        let mut ldefs = local_defs;
        while !(*ldefs).key.is_null() {
            if let Ok(k) = CStr::from_ptr((*ldefs).key).to_str() {
                let d = opt_cstr((*ldefs).desc).unwrap_or_default();
                let i = opt_cstr((*ldefs).info).unwrap_or_default();
                let v: HashMap<String, String> = parse_values(&(*ldefs).values).into_iter().collect();
                local_map.insert(k.to_owned(), (d, i, v));
            }
            ldefs = ldefs.add(1);
        }
    }
    loop {
        let key = (*us_defs).key;
        if key.is_null() {
            break;
        }
        let local_entry = CStr::from_ptr(key)
            .to_str()
            .ok()
            .and_then(|k| local_map.get(k));
        store_single_option_localized(
            key,
            (*us_defs).desc,
            std::ptr::null(),
            std::ptr::null(),
            (*us_defs).info,
            std::ptr::null(),
            &(*us_defs).values,
            (*us_defs).default_value,
            local_entry,
        );
        us_defs = us_defs.add(1);
    }
    true
}

/// 读取当前已注册的核心选项完整定义与当前值（供 UI 动态核心选项面板渲染）。
pub fn core_option_entries() -> Vec<CoreOptionEntry> {
    let map = options().lock().unwrap();
    let defs = option_defs().lock().unwrap();
    defs.iter()
        .map(|entry| {
            let mut item = entry.clone();
            if let Some(val) = map.get(&entry.key) {
                item.current_value = val.to_string_lossy().into_owned();
            }
            item
        })
        .collect()
}

/// 恢复所有已注册核心选项为各自默认值。
pub fn reset_core_options() {
    let defs = option_defs().lock().unwrap().clone();
    let mut map = options().lock().unwrap();
    for entry in defs {
        if let Ok(v) = CString::new(entry.default_value.as_str()) {
            map.insert(entry.key, v);
        }
    }
    super::context::session()
        .core_options_dirty
        .store(true, std::sync::atomic::Ordering::Release);
}

/// 写入核心选项（GET_VARIABLE 应答）。值为 UTF-8。
pub fn set_core_option(key: &str, value: &str) -> Result<(), String> {
    let value = CString::new(value).map_err(|_| "option value contains NUL".to_owned())?;
    options()
        .lock()
        .map_err(|_| "core options lock poisoned".to_owned())?
        .insert(key.to_owned(), value);
    super::context::session()
        .core_options_dirty
        .store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

pub struct InternalResolutionCapability {
    pub key: &'static str,
    pub values: &'static [&'static str],
    pub labels: &'static [&'static str],
}

const PSP_INTERNAL: [&str; 8] = [
    "480x272",
    "960x544",
    "1440x816",
    "1920x1088",
    "2400x1360",
    "2880x1632",
    "3360x1904",
    "3840x2176",
];
const PSP_LABELS: [&str; 8] = ["1×", "2×", "3×", "4×", "5×", "6×", "7×", "8×"];
const BOOL_VALUES: [&str; 2] = ["disabled", "enabled"];
const BOOL_LABELS: [&str; 2] = ["Native", "Enhanced 2×"];
const PCE_VALUES: [&str; 3] = ["auto", "lores", "hires"];
const PCE_LABELS: [&str; 3] = ["Auto", "Low resolution", "High resolution"];
const MAME_VALUES: [&str; 6] = [
    "original",
    "640x480",
    "1024x768",
    "1280x960",
    "1440x1080",
    "1600x1200",
];
const MAME_LABELS: [&str; 6] = [
    "Original",
    "640×480",
    "1024×768",
    "1280×960",
    "1440×1080",
    "1600×1200",
];
/// N64（mupen64plus-next，GLideN64）：`mupen64plus-43screensize` 的渲染视口尺寸，
/// 每档 = 原生 320×240 的整数倍。取 1×–8× 共 8 档（与界面的 internal 上限 8 对齐）。
const N64_VALUES: [&str; 8] = [
    "320x240",
    "640x480",
    "960x720",
    "1280x960",
    "1600x1200",
    "1920x1440",
    "2240x1680",
    "2560x1920",
];
const N64_LABELS: [&str; 8] = [
    "1× (320×240)",
    "2× (640×480)",
    "3× (960×720)",
    "4× (1280×960)",
    "5× (1600×1200)",
    "6× (1920×1440)",
    "7× (2240×1680)",
    "8× (2560×1920)",
];
/// Dreamcast（parallel-dc / flycast 派生）：`reicast_internal_resolution` 1x/2x/4x/8x。
const DC_VALUES: [&str; 4] = ["1x", "2x", "4x", "8x"];
const DC_LABELS: [&str; 4] = [
    "1× (640×480)",
    "2× (1280×960)",
    "4× (2560×1920)",
    "8× (5120×3840)",
];
/// GameCube（dolphin-emu libretro）：`dolphin_efb_scale` = EFB 内部渲染倍率，
/// 原生 640×528 的整数倍；核心提供 1–12，这里取与界面 internal 上限 8 对齐的 1–8。
const GC_VALUES: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];
const GC_LABELS: [&str; 8] = [
    "1× (640×528)",
    "2× (1280×1056)",
    "3× (1920×1584)",
    "4× (2560×2112)",
    "5× (3200×2640)",
    "6× (3840×3168)",
    "7× (4480×3696)",
    "8× (5120×4224)",
];
/// PS Vita（vita3k libretro）：`vita3k_resolution_multiplier` 1–4（原生 960×544）。
const PSV_VALUES: [&str; 4] = ["1", "2", "3", "4"];
const PSV_LABELS: [&str; 4] = [
    "1× (960×544)",
    "2× (1920×1088)",
    "3× (2880×1632)",
    "4× (3840×2176)",
];
/// Wii U（parallel-gx2 / Cemu libretro）：`cemu_internal_resolution` 1×–3×。
/// 严格遵循全平台 `internal = 1 => 1× 原生` 契约，避免继承全局 `internal = 1` 时意外跌落至
/// `0.25x (320×180)` 导致画面糊成马赛克；如需降分辨率档位仍可在「核心选项」手动选择。
const WIIU_VALUES: [&str; 4] = ["native", "1.5x", "2x", "3x"];
const WIIU_LABELS: [&str; 4] = [
    "1× Native (1280×720)",
    "1.5× (1920×1080)",
    "2× (2560×1440)",
    "3× (3840×2160)",
];
/// PS2（pcsx2_libretro）：`pcsx2_upscale_multiplier` 1x (Native) / 2x / 4x / 8x（重启/重开游戏生效）。
const PS2_VALUES: [&str; 4] = ["1x (Native)", "2x", "4x", "8x"];
const PS2_LABELS: [&str; 4] = ["1× Native", "2×", "4×", "8×"];
/// Nintendo 3DS（citra_libretro）：`citra_resolution_factor` 1×–8×（上屏原生 400×240，
/// 核心提供 1×–10×，这里取与界面 internal 上限 8 对齐的 1×–8×）。
const CITRA_VALUES: [&str; 8] = [
    "1x (Native)",
    "2x",
    "3x",
    "4x",
    "5x",
    "6x",
    "7x",
    "8x",
];
const CITRA_LABELS: [&str; 8] = [
    "1× (400×240)",
    "2× (800×480)",
    "3× (1200×720)",
    "4× (1600×960)",
    "5× (2000×1200)",
    "6× (2400×1440)",
    "7× (2800×1680)",
    "8× (3200×1920)",
];

pub struct AnisotropyCapability {
    pub key: &'static str,
    pub values: &'static [&'static str],
}

const PS2_AF: [&str; 5] = ["disabled", "2x", "4x", "8x", "16x"];
const PSV_AF: [&str; 5] = ["1", "2", "4", "8", "16"];

impl AnisotropyCapability {
    /// 将 0-based 各向异性过滤档位（0=关闭, 1..=4 => 2×..16×）映射到核心选项值。
    pub fn value_for(&self, level: u32) -> &'static str {
        let idx = (level as usize).min(self.values.len().saturating_sub(1));
        self.values[idx]
    }
}

/// 返回支持「画面与着色器」各向异性过滤调节的核心能力（当前：PSP / PS2 / PSV）。
pub fn anisotropy_capability(platform: &str) -> Option<AnisotropyCapability> {
    match platform {
        "psp" => Some(AnisotropyCapability {
            key: "ppsspp_texture_anisotropic_filtering",
            values: &PSP_AF,
        }),
        "ps2" => Some(AnisotropyCapability {
            key: "pcsx2_anisotropic_filtering",
            values: &PS2_AF,
        }),
        "psv" => Some(AnisotropyCapability {
            key: "vita3k_anisotropic_filtering",
            values: &PSV_AF,
        }),
        _ => None,
    }
}

/// 动态写入核心各向异性过滤倍率；返回 `false` 表示该平台未接入统一 AF 能力。
pub fn set_anisotropic_filtering(platform: &str, level: u32) -> Result<bool, String> {
    let Some(capability) = anisotropy_capability(platform) else {
        return Ok(false);
    };
    set_core_option(capability.key, capability.value_for(level))?;
    Ok(true)
}

impl InternalResolutionCapability {
    /// 将 1-based 界面档位钳位映射到对应核心选项值，保证超出上限时取最高档而非回卷。
    pub fn value_for(&self, scale: u32) -> &'static str {
        let idx = scale.saturating_sub(1) as usize;
        self.values[idx.min(self.values.len().saturating_sub(1))]
    }

    /// 将 1-based 界面档位钳位映射到展示标签，与 [`Self::value_for`] 保持严格一致。
    pub fn label_for(&self, scale: u32) -> &'static str {
        let idx = scale.saturating_sub(1) as usize;
        self.labels[idx.min(self.labels.len().saturating_sub(1))]
    }
}

/// 返回已核对过的核心内部渲染选项。MAME 选项只作用于 vector 游戏。
pub fn internal_resolution_capability(platform: &str) -> Option<InternalResolutionCapability> {
    match platform {
        "psp" => Some(InternalResolutionCapability {
            key: "ppsspp_internal_resolution",
            values: &PSP_INTERNAL,
            labels: &PSP_LABELS,
        }),
        "ps1" => Some(InternalResolutionCapability {
            key: "pcsx_rearmed_scale_hires",
            values: &BOOL_VALUES,
            labels: &BOOL_LABELS,
        }),
        "pce" => Some(InternalResolutionCapability {
            key: "pce_scaling",
            values: &PCE_VALUES,
            labels: &PCE_LABELS,
        }),
        "arcade" => Some(InternalResolutionCapability {
            key: "mame2003-plus_vector_resolution",
            values: &MAME_VALUES,
            labels: &MAME_LABELS,
        }),
        "n64" => Some(InternalResolutionCapability {
            key: "mupen64plus-43screensize",
            values: &N64_VALUES,
            labels: &N64_LABELS,
        }),
        "dreamcast" => Some(InternalResolutionCapability {
            key: "reicast_internal_resolution",
            values: &DC_VALUES,
            labels: &DC_LABELS,
        }),
        "gc" => Some(InternalResolutionCapability {
            key: "dolphin_efb_scale",
            values: &GC_VALUES,
            labels: &GC_LABELS,
        }),
        "psv" => Some(InternalResolutionCapability {
            key: "vita3k_resolution_multiplier",
            values: &PSV_VALUES,
            labels: &PSV_LABELS,
        }),
        "wiiu" => Some(InternalResolutionCapability {
            key: "cemu_internal_resolution",
            values: &WIIU_VALUES,
            labels: &WIIU_LABELS,
        }),
        "ps2" => Some(InternalResolutionCapability {
            key: "pcsx2_upscale_multiplier",
            values: &PS2_VALUES,
            labels: &PS2_LABELS,
        }),
        "3ds" => Some(InternalResolutionCapability {
            key: "citra_resolution_factor",
            values: &CITRA_VALUES,
            labels: &CITRA_LABELS,
        }),
        _ => None,
    }
}

/// 更新支持内部渲染选项的核心。返回 false 表示该平台没有已知选项。
pub fn set_internal_resolution(platform: &str, scale: u32) -> Result<bool, String> {
    let Some(capability) = internal_resolution_capability(platform) else {
        return Ok(false);
    };
    let value = capability.value_for(scale);
    set_core_option(capability.key, value)?;
    if platform == "n64" && FORCE_VULKAN_N64.load(std::sync::atomic::Ordering::Relaxed) {
        let parallel_scale = match scale {
            0..=1 => "1x",
            2..=3 => "2x",
            4..=7 => "4x",
            _ => "8x",
        };
        let _ = set_core_option("mupen64plus-parallel-rdp-upscaling", parallel_scale);
    }
    Ok(true)
}

/// 已确认支持可调内部渲染倍率的核心 option key。melonDS bundled core
/// 只提供屏幕布局和间距选项，没有内部分辨率倍率，因此有意不列入此表。
pub fn internal_resolution_option(platform: &str) -> Option<&'static str> {
    internal_resolution_capability(platform).map(|capability| capability.key)
}

/// 当前核心选项表快照（诊断用：确认核心注册的默认值是否生效）。
pub fn core_options_snapshot() -> Vec<(String, String)> {
    options()
        .lock()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), value.to_string_lossy().into_owned()))
        .collect()
}

// PPSSPP 1ddfe7da 的核心选项值与 UI 标签不同。非法分辨率会让 Vulkan
// 以 0×0 创建 backbuffer。mulitsample 是该核心实际注册的拼写。
pub const PSP_AF: [&str; 5] = ["disabled", "2x", "4x", "8x", "16x"];
pub const PSP_UPSCALE: [&str; 5] = ["disabled", "2x", "3x", "4x", "5x"];
pub const PSP_MSAA: [&str; 4] = ["Disabled", "x2", "x4", "x8"];

pub(super) fn apply_psp_options(
    map: &mut HashMap<String, CString>,
    settings: retrobox_video::graphics::Options,
) {
    let o = settings.normalize(false);
    let scale = std::env::var("RETROBOX_PSP_INTERNAL_RESOLUTION")
        .ok()
        .and_then(|v| v.trim().trim_end_matches('x').parse::<u32>().ok())
        .unwrap_or(o.internal)
        .clamp(1, 8);
    for (key, value) in [
        ("ppsspp_internal_resolution", PSP_INTERNAL[scale as usize - 1]),
        (
            "ppsspp_texture_anisotropic_filtering",
            PSP_AF[o.anisotropy as usize],
        ),
        ("ppsspp_texture_scaling_type", "xbrz"),
        (
            "ppsspp_texture_scaling_level",
            PSP_UPSCALE[o.upscale as usize],
        ),
        ("ppsspp_mulitsample_level", PSP_MSAA[o.msaa as usize]),
    ] {
        map.insert(key.to_owned(), CString::new(value).unwrap());
    }
    // 默认中等音频缓冲（64 样本混音块 vs low=16），显著降低 PSP 音频中断密度与欠载爆音；用户可自行覆盖。
    map.entry("ppsspp_audio_latency".to_owned())
        .or_insert_with(|| CString::new("medium").unwrap());
}

/// 按平台档案与当前宿主 OS 最优适配矩阵重置核心选项表，确保核心注册默认值之前
/// 已写入最佳适配后端与稳定参数。
pub(super) fn seed_core_options(profile: &PlatformProfile) {
    option_defs().lock().unwrap().clear();
    let mut map = options().lock().unwrap();
    map.clear();

    let selection = select_runtime_for_profile(profile.id);
    apply_selection_state(&selection);
    for &(key, value) in &selection.options {
        if let Ok(value) = CString::new(value) {
            map.insert(key.to_owned(), value);
        }
    }
    if let Some(diag) = &selection.diagnostic {
        eprintln!("[render-fit] {diag}");
    }
    if profile.id == "psp" {
        apply_psp_options(&mut map, Default::default());
    }
    super::context::session()
        .core_options_dirty
        .store(false, std::sync::atomic::Ordering::Release);
}
