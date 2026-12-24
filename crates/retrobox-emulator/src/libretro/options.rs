//! 核心选项表（GET_VARIABLE / SET_CORE_OPTIONS*）与各平台图形能力配置。

use super::ffi::{
    CoreOptionDefinition, CoreOptionV2Definition, CoreOptionValue, CoreOptionsV2, Variable,
    RETRO_LANGUAGE_CHINESE_SIMPLIFIED, RETRO_LANGUAGE_ENGLISH,
};
use super::options_zh::{translate_option_desc, translate_option_info, translate_option_value};
use retrobox_domain::platform::PlatformProfile;
use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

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

static CORE_LANGUAGE_ENGLISH: AtomicBool = AtomicBool::new(false);

/// 设置核心请求 `ENV_GET_LANGUAGE` 时回答英语或简体中文（默认简体中文）。
pub fn set_core_language_english(is_english: bool) {
    CORE_LANGUAGE_ENGLISH.store(is_english, Ordering::Relaxed);
}

pub fn core_language_is_english() -> bool {
    CORE_LANGUAGE_ENGLISH.load(Ordering::Relaxed)
}

pub(super) fn retro_language_id() -> u32 {
    if core_language_is_english() {
        RETRO_LANGUAGE_ENGLISH
    } else {
        RETRO_LANGUAGE_CHINESE_SIMPLIFIED
    }
}

static CORE_OPTION_DEFS: OnceLock<Mutex<Vec<CoreOptionEntry>>> = OnceLock::new();

fn option_defs() -> &'static Mutex<Vec<CoreOptionEntry>> {
    CORE_OPTION_DEFS.get_or_init(|| Mutex::new(Vec::new()))
}

/// 核心选项表（GET_VARIABLE）。全局共享：同一时刻只有一个活跃核心在消费选项，
/// 每次核心加载时按平台档案重置。选项 CString 常驻，保证回调返回的指针有效。
static CORE_OPTIONS: OnceLock<Mutex<HashMap<String, CString>>> = OnceLock::new();
pub(super) static CORE_OPTIONS_DIRTY: AtomicBool = AtomicBool::new(false);

/// 关闭硬件渲染时同时拒绝前端偏好与实际上下文请求。
pub(super) static HW_RENDER_ALLOWED: AtomicBool = AtomicBool::new(true);

/// 当前正在加载/运行的核心平台 id（GET_PREFERRED_HW_RENDER 按核心图形栈
/// 应答：GL 系核心应答 OpenGL Core，Vulkan 系核心应答 Vulkan）。
pub(super) static CURRENT_PROFILE: Mutex<String> = Mutex::new(String::new());

/// 3DS 后端：Citra 走 Vulkan 渲染（MoltenVK），绕开 macOS OpenGL 4.1 对
/// GLSL 430 的限制。需补丁版 citra_libretro.dylib（恢复 citra_graphics_api
/// 选项 + 无 surface 的 swapchain）。macOS 上**默认开启**（补丁版核心已随仓）；
/// 设 `RETROBOX_3DS_BACKEND=opengl`（或 off/0/false）可显式退回旧的 GL 路径。
pub(super) static FORCE_VULKAN_3DS: AtomicBool = AtomicBool::new(false);

pub(super) fn options() -> &'static Mutex<HashMap<String, CString>> {
    CORE_OPTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn three_ds_vulkan_from_env(value: Option<&str>) -> bool {
    match value {
        Some(v) if !v.trim().is_empty() => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "opengl" | "gl" | "off" | "0" | "false"
        ),
        _ => cfg!(target_os = "macos"),
    }
}

/// 3DS 是否走 Vulkan 后端（macOS 默认 true；可用环境变量显式关闭）。
pub fn three_ds_vulkan_requested() -> bool {
    three_ds_vulkan_from_env(std::env::var("RETROBOX_3DS_BACKEND").ok().as_deref())
}

pub(super) fn hw_context_is_gl_profile() -> bool {
    match CURRENT_PROFILE.lock().unwrap().as_str() {
        // 3DS 实验路径下改答 Vulkan；默认仍按 GL 系核心应答。
        "3ds" => !FORCE_VULKAN_3DS.load(std::sync::atomic::Ordering::Relaxed),
        "n64" | "ps1" => true,
        _ => false,
    }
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
    let choices = parse_values(values);
    let (desc_up, info_up, val_up) = match local {
        Some((d, i, v)) => (d.clone(), i.clone(), v.clone()),
        None => (String::new(), String::new(), HashMap::new()),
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
    CORE_OPTIONS_DIRTY.store(true, std::sync::atomic::Ordering::Release);
}

/// 写入核心选项（GET_VARIABLE 应答）。值为 UTF-8。
pub fn set_core_option(key: &str, value: &str) -> Result<(), String> {
    let value = CString::new(value).map_err(|_| "option value contains NUL".to_owned())?;
    options()
        .lock()
        .map_err(|_| "core options lock poisoned".to_owned())?
        .insert(key.to_owned(), value);
    CORE_OPTIONS_DIRTY.store(true, std::sync::atomic::Ordering::Release);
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
        _ => None,
    }
}

/// 更新支持内部渲染选项的核心。返回 false 表示该平台没有已知选项。
pub fn set_internal_resolution(platform: &str, scale: u32) -> Result<bool, String> {
    let Some(capability) = internal_resolution_capability(platform) else {
        return Ok(false);
    };
    let index = scale.saturating_sub(1) as usize;
    let value = capability
        .values
        .get(index)
        .copied()
        .unwrap_or(capability.values[0]);
    set_core_option(capability.key, value)?;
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

pub(super) fn set_psp_backend(map: &mut HashMap<String, CString>, vulkan: bool) {
    HW_RENDER_ALLOWED.store(vulkan, std::sync::atomic::Ordering::Relaxed);
    for (key, value) in [
        ("ppsspp_backend", if vulkan { "vulkan" } else { "none" }),
        (
            "ppsspp_software_rendering",
            if vulkan { "disabled" } else { "enabled" },
        ),
        (
            "ppsspp_auto_frameskip",
            if vulkan { "disabled" } else { "enabled" },
        ),
    ] {
        map.insert(key.to_owned(), CString::new(value).unwrap());
    }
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
}

/// 按平台档案重置选项表。平台预置值在核心注册默认值之前写入，保证首配可控。
pub(super) fn seed_core_options(profile: &PlatformProfile) {
    option_defs().lock().unwrap().clear();
    let mut map = options().lock().unwrap();
    map.clear();
    // 每次 load 重置 hw render 准入：默认放行（各平台现状不变），PSP 分支
    // 按渲染模式收紧（见 HW_RENDER_ALLOWED 注释）。
    HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
    FORCE_VULKAN_3DS.store(false, std::sync::atomic::Ordering::Relaxed);
    if profile.id == "3ds" {
        for (key, value) in [
            ("citra_use_hw_shaders", "disabled"),
            // Citra 磁盘 Vulkan pipeline cache 在 load_rom 阶段同步编译全部
            // 缓存管线，会把 MoltenVK 启动拖到 12-20+ 秒；默认关闭以避免启动冻结。
            ("citra_use_hw_shader_cache", "disabled"),
        ] {
            if let Ok(value) = CString::new(value) {
                map.insert(key.to_owned(), value);
            }
        }
        if three_ds_vulkan_requested() {
            // 3DS 实验路径：加载前显式把 Citra 的图形 API 固定为 Vulkan（运行中
            // 不热切换）。核心需要补丁版才能读到 citra_graphics_api 变量。
            FORCE_VULKAN_3DS.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Ok(value) = CString::new("Vulkan") {
                map.insert("citra_graphics_api".to_owned(), value);
            }
        }
    }
    if profile.id == "nds" {
        // melonDS 经 parked_unload 驻留核心，与 GL context 生命周期交互未
        // 验证；保持软件渲染（已实测稳定）。GL 系准入仅对 n64/3ds/ps1 开放。
        HW_RENDER_ALLOWED.store(false, std::sync::atomic::Ordering::Relaxed);
        for (key, value) in [
            ("melonds_boot_directly", "enabled"),
            ("melonds_touch_mode", "Touch"),
        ] {
            if let Ok(value) = CString::new(value) {
                map.insert(key.to_owned(), value);
            }
        }
    } else if profile.id == "psp" {
        let backend = std::env::var("RETROBOX_PSP_BACKEND").unwrap_or_default();
        let vulkan = match backend.trim() {
            "vulkan" => true,
            "" | "auto" => cfg!(target_os = "macos"),
            _ => false,
        };
        set_psp_backend(&mut map, vulkan);
        apply_psp_options(&mut map, Default::default());
    }
    CORE_OPTIONS_DIRTY.store(false, std::sync::atomic::Ordering::Release);
}
