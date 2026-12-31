//! One committed directory per (platform, content hash). The directory itself is the index entry.
//! No URI, provider path or user-supplied name ever becomes a filesystem component.
use crate::platforms;
use retrobox_domain::platform::LAZY_ROM_LIMIT;
use retrobox_platform::bios::{BiosFileStatus, BiosReport, PLATFORM_BIOS};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const ANDROID_BIOS_PLATFORMS: &[&str] = &[
    "nes", "nds", "gba", "pce", "arcade", "ps1", "segacd", "saturn", "pcfx", "dreamcast", "psp",
    "3ds", "ps2", "psv", "wiiu",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidBiosRow {
    pub platform: &'static str,
    pub platform_name: &'static str,
    pub name: &'static str,
    pub required: bool,
    pub ready: bool,
    pub invalid_size: bool,
    pub detail: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Game {
    pub platform: String,
    pub ext: String,
    pub hash: String,
    pub title: String,
    pub bytes: u64,
    pub played: u128,
    pub favorite: bool,
}

fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

pub(crate) fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Sanitize an arcade MAME/FBNeo set name stem (`[A-Za-z0-9_.-]{1,64}`) without path components.
pub fn arcade_set_stem(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(64)
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "arcade".to_owned()
    } else {
        clean
    }
}

fn sanitize_rel_filename(raw: &str) -> Option<String> {
    let base = raw
        .replace('\\', "/")
        .rsplit('/')
        .next()?
        .trim()
        .to_owned();
    if base.is_empty() || base == "." || base == ".." || base.chars().any(char::is_control) {
        return None;
    }
    Some(base)
}

pub fn parse_cue_referenced_files(cue_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in cue_text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_prefix("FILE")
            .or_else(|| trimmed.strip_prefix("file"))
            .filter(|r| r.starts_with(char::is_whitespace))
        else {
            continue;
        };
        let rest = rest.trim_start();
        let raw_name = if let Some(after_q) = rest.strip_prefix('"') {
            after_q.split('"').next().unwrap_or("")
        } else {
            rest.split_whitespace().next().unwrap_or("")
        };
        if let Some(clean) = sanitize_rel_filename(raw_name) {
            let key = clean.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(clean);
            }
        }
    }
    out
}

pub fn parse_m3u_entries(m3u_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in m3u_text.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(clean) = sanitize_rel_filename(trimmed) {
            let key = clean.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(clean);
            }
        }
    }
    out
}

pub fn parse_gdi_referenced_files(gdi_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in gdi_text.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let raw_name = if let Some((_, after_open)) = trimmed.split_once('"') {
            after_open.split('"').next().unwrap_or("")
        } else {
            let mut cols = trimmed.split_whitespace();
            let _track = cols.next();
            let _lba = cols.next();
            let _mode = cols.next();
            let _sector = cols.next();
            cols.next().unwrap_or("")
        };
        if let Some(clean) = sanitize_rel_filename(raw_name) {
            let key = clean.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(clean);
            }
        }
    }
    out
}

fn sanitize_rel_subpath(raw: &str) -> Option<String> {
    let norm = raw.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for seg in norm.split('/') {
        let s = seg.trim();
        if s.is_empty() || s == "." || s == ".." || s.chars().any(char::is_control) {
            return None;
        }
        parts.push(s);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

pub(crate) fn find_rom_in(dir: &Path, platform: &str) -> Option<(PathBuf, String)> {
    if matches!(platform, "ps1" | "segacd" | "saturn" | "pcfx" | "dreamcast") {
        if let Ok(entry_name) = fs::read_to_string(dir.join("entry")) {
            if let Some(clean) = sanitize_rel_filename(&entry_name) {
                let candidate = dir.join("disc").join(&clean);
                if candidate.is_file() {
                    let ext = candidate
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("cue")
                        .to_ascii_lowercase();
                    return Some((candidate, ext));
                }
            }
        }
        if platform == "ps1" {
            let zipped = dir.join("game.zip");
            if zipped.is_file() {
                return Some((zipped, "zip".to_owned()));
            }
        }
    }
    if matches!(platform, "wiiu" | "psv") && dir.join("bundle").is_dir() {
        if let Ok(entry_rel) = fs::read_to_string(dir.join("entry")) {
            if let Some(clean_rel) = sanitize_rel_subpath(&entry_rel) {
                let mut candidate = dir.join("bundle");
                for seg in clean_rel.split('/') {
                    candidate.push(seg);
                }
                if candidate.is_file() {
                    let ext = candidate
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or(if platform == "psv" { "vpk" } else { "rpx" })
                        .to_ascii_lowercase();
                    return Some((candidate, ext));
                }
            }
        }
    }
    let plat = platforms::find(platform)?;
    for ext in plat.extensions {
        let candidate = dir.join(format!("game.{ext}"));
        if candidate.is_file() {
            return Some((candidate, (*ext).to_owned()));
        }
    }
    None
}

pub fn rom_for(root: &Path, platform: &str, hash: &str) -> PathBuf {
    assert!(valid_hash(hash));
    let plat = platforms::find(platform).expect("supported Android platform");
    let dir = root.join(platform).join(hash);
    find_rom_in(&dir, platform)
        .map(|(p, _)| p)
        .unwrap_or_else(|| dir.join(format!("game.{}", plat.default_ext)))
}

/// Resolve the path passed to `LibretroCore::load_rom`.
/// For `arcade` (FBNeo), hard-link the content-addressed archive under `<setname>.<ext>` (plus sibling
/// BIOS/parent archives such as `neogeo.zip`) inside a private temporary directory because FBNeo
/// selects drivers strictly by filename stem.
pub fn launch_rom_path(
    root: &Path,
    platform: &str,
    hash: &str,
) -> Result<(PathBuf, Option<tempfile::TempDir>), String> {
    let rom = rom_for(root, platform, hash);
    if platform != "arcade" {
        return Ok((rom, None));
    }
    let ext = rom
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("zip");
    let read_stem = |dir: &Path| {
        fs::read_to_string(dir.join("setname"))
            .or_else(|_| fs::read_to_string(dir.join("title")))
            .map(|s| arcade_set_stem(&s))
            .unwrap_or_else(|_| "arcade".to_owned())
    };
    let arcade_dir = root.join("arcade");
    let staging = tempfile::Builder::new()
        .prefix(".fbneo-")
        .tempdir_in(root)
        .map_err(|e| format!("无法准备街机启动目录: {e}"))?;
    if let Ok(entries) = fs::read_dir(&arcade_dir) {
        for entry in entries.flatten() {
            let entry_hash = entry.file_name().to_string_lossy().into_owned();
            if entry_hash == hash || !valid_hash(&entry_hash) {
                continue;
            }
            if let Some((sib_rom, sib_ext)) = find_rom_in(&entry.path(), "arcade") {
                let sib_stem = read_stem(&entry.path());
                let dst = staging.path().join(format!("{sib_stem}.{sib_ext}"));
                if !dst.exists() {
                    let _ = fs::hard_link(&sib_rom, &dst);
                }
                let sib_chd_dir = entry.path().join("chd");
                if sib_chd_dir.is_dir() {
                    if let Ok(chds) = fs::read_dir(&sib_chd_dir) {
                        let dst_sub = staging.path().join(&sib_stem);
                        let _ = fs::create_dir_all(&dst_sub);
                        for chd in chds.flatten() {
                            let p = chd.path();
                            if p.is_file() {
                                let dst_chd = dst_sub.join(chd.file_name());
                                if !dst_chd.exists() && fs::hard_link(&p, &dst_chd).is_err() {
                                    let _ = fs::copy(&p, &dst_chd);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Ok(root_entries) = fs::read_dir(root) {
        for entry in root_entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = fname.to_ascii_lowercase();
            if (lower.ends_with(".zip") || lower.ends_with(".7z")) && is_known_bios_filename(fname) {
                let bios_dst = staging.path().join(fname);
                if !bios_dst.exists() && fs::hard_link(&path, &bios_dst).is_err() {
                    let _ = fs::copy(&path, &bios_dst);
                }
            }
        }
    }
    let target_dir = arcade_dir.join(hash);
    let target_stem = read_stem(&target_dir);
    let target_chd_dir = target_dir.join("chd");
    if target_chd_dir.is_dir() {
        if let Ok(chds) = fs::read_dir(&target_chd_dir) {
            let dst_sub = staging.path().join(&target_stem);
            let _ = fs::create_dir_all(&dst_sub);
            for chd in chds.flatten() {
                let p = chd.path();
                if p.is_file() {
                    let dst_chd = dst_sub.join(chd.file_name());
                    if !dst_chd.exists() && fs::hard_link(&p, &dst_chd).is_err() {
                        let _ = fs::copy(&p, &dst_chd);
                    }
                }
            }
        }
    }
    let target_link = staging.path().join(format!("{target_stem}.{ext}"));
    if target_link.exists() {
        let _ = fs::remove_file(&target_link);
    }
    if fs::hard_link(&rom, &target_link).is_err() {
        fs::copy(&rom, &target_link).map_err(|e| format!("无法准备街机包: {e}"))?;
    }
    Ok((target_link, Some(staging)))
}

pub fn attach_arcade_chd(
    root: &Path,
    hash: &str,
    chd_name: &str,
    mut source: impl Read,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    assert!(valid_hash(hash));
    let clean = sanitize_rel_filename(chd_name).ok_or("街机 CHD 文件名无效")?;
    if !clean.to_ascii_lowercase().ends_with(".chd") {
        return Err("不是 .chd 文件".into());
    }
    let chd_dir = root.join("arcade").join(hash).join("chd");
    fs::create_dir_all(&chd_dir).map_err(disk)?;
    let dest = chd_dir.join(&clean);
    if dest.is_file() {
        return Ok(());
    }
    let tmp = tempfile::NamedTempFile::new_in(&chd_dir).map_err(disk)?;
    let mut out = File::create(tmp.path()).map_err(disk)?;
    let limit = platforms::max_rom_bytes("arcade");
    let mut total = 0u64;
    let mut buf = vec![0u8; 65536];
    let mut head = Vec::with_capacity(8);
    loop {
        if cancelled() {
            return Err("已取消导入".into());
        }
        let n = source.read(&mut buf).map_err(|_| "读取街机 CHD 失败")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Err("街机 CHD 超过 2 GiB 上限".into());
        }
        if head.len() < 8 {
            let take = n.min(8 - head.len());
            head.extend_from_slice(&buf[..take]);
        }
        out.write_all(&buf[..n]).map_err(disk)?;
    }
    if !head.starts_with(b"MComprHD") {
        return Err("不是有效的 CHD 映像".into());
    }
    out.sync_all().map_err(disk)?;
    drop(out);
    tmp.persist(&dest).map_err(|e| disk(e.error))?;
    Ok(())
}

pub fn cleanup_stale_sessions(root: &Path) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with(".fbneo-") && entry.path().is_dir() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

pub fn setname_for(root: &Path, platform: &str, hash: &str) -> Option<String> {
    if platform != "arcade" {
        return None;
    }
    fs::read_to_string(root.join(platform).join(hash).join("setname"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

#[cfg(any(target_os = "android", test))]
#[allow(dead_code)]
pub fn rom(root: &Path, hash: &str) -> PathBuf {
    rom_for(root, "nes", hash)
}

fn dir_total_bytes(dir: &Path) -> u64 {
    let mut sum = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        if let Ok(entries) = fs::read_dir(cur) {
            for entry in entries.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_file() {
                        if let Ok(meta) = entry.metadata() {
                            sum = sum.saturating_add(meta.len());
                        }
                    } else if ft.is_dir() {
                        stack.push(entry.path());
                    }
                }
            }
        }
    }
    sum
}

fn metadata(dir: &Path, platform: &str, hash: String) -> io::Result<Game> {
    let title = fs::read_to_string(dir.join("title"))?;
    let (rom_path, ext) =
        find_rom_in(dir, platform).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let bytes = if dir.join("disc").is_dir() {
        dir_total_bytes(&dir.join("disc")).max(fs::metadata(&rom_path)?.len())
    } else if dir.join("bundle").is_dir() {
        dir_total_bytes(&dir.join("bundle")).max(fs::metadata(&rom_path)?.len())
    } else if dir.join("chd").is_dir() {
        fs::metadata(&rom_path)?
            .len()
            .saturating_add(dir_total_bytes(&dir.join("chd")))
    } else {
        fs::metadata(&rom_path)?.len()
    };
    let played = fs::read_to_string(dir.join("played"))
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    Ok(Game {
        platform: platform.to_owned(),
        ext,
        hash,
        title,
        bytes,
        played,
        favorite: dir.join("favorite").is_file(),
    })
}

pub fn scan(root: &Path) -> io::Result<Vec<Game>> {
    if let Ok(root_entries) = fs::read_dir(root) {
        for entry in root_entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if (name.starts_with(".import-") || name.starts_with(".removed-"))
                && entry.file_type().is_ok_and(|t| t.is_dir())
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    let mut entries = Vec::new();
    for plat in platforms::all() {
        let base = root.join(plat.id);
        fs::create_dir_all(&base)?;
        for dir in fs::read_dir(&base)? {
            let dir = dir?;
            let hash = dir.file_name().to_string_lossy().into_owned();
            if !dir.file_type()?.is_dir() {
                continue;
            }
            if hash.starts_with(".import-") || hash.starts_with(".removed-") {
                fs::remove_dir_all(dir.path())?;
            } else if valid_hash(&hash) {
                if let Ok(game) = metadata(&dir.path(), plat.id, hash) {
                    entries.push(game);
                }
            }
        }
    }
    entries.sort_by(|a, b| {
        b.played
            .cmp(&a.played)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.platform.cmp(&b.platform))
            .then_with(|| a.hash.cmp(&b.hash))
    });
    Ok(entries)
}

pub fn rename(root: &Path, platform: &str, hash: &str, title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 80 || title.chars().any(char::is_control) {
        return Err("游戏名称应为 1–80 个可见字符".into());
    }
    atomic_write(&root.join(platform).join(hash).join("title"), title.as_bytes()).map_err(disk)?;
    Ok(title.to_owned())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn default_true() -> bool {
    true
}

fn default_deadzone() -> u8 {
    15
}

fn default_one() -> u8 {
    1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MobilePrefs {
    pub size_index: u8,
    pub position_index: u8,
    pub opacity_index: u8,
    pub recent: bool,
    pub cover_auto: bool,
    pub volume: u8,
    pub muted: bool,
    #[serde(default = "default_true")]
    pub landscape: bool,
    /// `0` = 自动 (FBNeo 优先 / MAME 独占路由)、`1` = 强制 FBNeo、`2` = 强制 MAME 2003-Plus
    pub arcade_core: u8,
    /// 左/右摇杆死区百分比（`10..=50`，默认 `15`）
    #[serde(default = "default_deadzone")]
    pub deadzone_pct: u8,
    /// 按键提示风格：`0=auto`, `1=xbox`, `2=ps`, `3=switch`
    pub prompt_style: u8,
    /// PlayStation × ↔ ○ 确认键互换
    pub ps_swap: bool,
    /// 震动反馈（手柄或机身线性马达）
    #[serde(default = "default_true")]
    pub rumble_enabled: bool,
    /// 6 轴重力/陀螺仪体感输入
    #[serde(default = "default_true")]
    pub motion_enabled: bool,
    /// 右摇杆模拟体感倾斜（当核心支持传感器且无独立体感操作时）
    #[serde(default = "default_true")]
    pub stick_motion: bool,
    /// 界面语言切换（`false` = 简体中文、`true` = English）
    pub is_english: bool,
    /// 横屏全屏渲染（画面全屏铺展，虚拟手柄半透明悬浮其上）；关闭时预留左右实体把手区
    #[serde(default = "default_true")]
    pub fullscreen_overlay: bool,
    /// 避让挖孔/刘海安全区（仅当画面被裁切遮挡时开启）
    #[serde(default)]
    pub avoid_cutout: bool,
    /// 外接实体手柄时自动隐藏虚拟按键
    #[serde(default = "default_true")]
    pub auto_hide_pad: bool,
    /// 移动端画面填充策略：`0=智能满屏(4:3等比占满高/16:9铺满)`, `1=严格等比`, `2=微裁切铺满(<=6%)`, `3=全屏拉伸`
    #[serde(default)]
    pub screen_fill_mode: u8,
    /// 浮动摇杆动态圆心（手指落点即圆心）
    #[serde(default = "default_true")]
    pub floating_stick: bool,
    /// 四指爪式肩键布局（`false` = 拇指友好弧位，`true` = 上沿四指爪式）
    #[serde(default)]
    pub claw_shoulders: bool,
    /// ABXY/XYAB 连滑触发双键桥接
    #[serde(default = "default_true")]
    pub chord_bridge: bool,
    /// 虚拟按键触感反馈等级：`0=关闭`, `1=轻触(推荐)`, `2=标准`
    #[serde(default = "default_one")]
    pub haptic_level: u8,
    /// 无触摸 3 秒后虚拟手柄自动淡出至 ~45% 透明度
    #[serde(default = "default_true")]
    pub idle_fade: bool,
    /// 虚拟手柄视觉皮肤：`0=高透玻璃`, `1=极简轮廓(推荐)`, `2=经典实心`
    #[serde(default = "default_one")]
    pub pad_theme: u8,
    /// 十字键八向斜角容差：`0=紧凑30°`, `1=均衡45°(推荐)`, `2=格斗52°`
    #[serde(default = "default_one")]
    pub diagonal_bias: u8,
    /// 全局性能监控浮层开关（包含 FPS/分辨率/CPU/功耗及联机实时延迟毫秒数）
    #[serde(default = "default_true")]
    pub perf_enabled: bool,
    /// 减少动效（简化卡片及加载/退出转场动画）
    #[serde(default)]
    pub reduce_motion: bool,
}

impl Default for MobilePrefs {
    fn default() -> Self {
        Self {
            size_index: 1,
            position_index: 0,
            opacity_index: 1,
            recent: false,
            cover_auto: true,
            volume: 100,
            muted: false,
            landscape: true,
            arcade_core: 0,
            deadzone_pct: 15,
            prompt_style: 0,
            ps_swap: false,
            rumble_enabled: true,
            motion_enabled: true,
            stick_motion: true,
            is_english: false,
            fullscreen_overlay: true,
            avoid_cutout: false,
            auto_hide_pad: true,
            screen_fill_mode: 0,
            floating_stick: true,
            claw_shoulders: false,
            chord_bridge: true,
            haptic_level: 1,
            idle_fade: true,
            pad_theme: 1,
            diagonal_bias: 1,
            perf_enabled: true,
            reduce_motion: false,
        }
    }
}

impl MobilePrefs {
    pub fn normalized(mut self) -> Self {
        self.size_index = self.size_index.min(2);
        self.position_index = self.position_index.min(2);
        self.opacity_index = self.opacity_index.min(2);
        self.volume = self.volume.min(100);
        self.arcade_core = self.arcade_core.min(2);
        self.deadzone_pct = self.deadzone_pct.clamp(10, 50);
        self.prompt_style = self.prompt_style.min(3);
        self.screen_fill_mode = self.screen_fill_mode.min(3);
        self.haptic_level = self.haptic_level.min(2);
        self.pad_theme = self.pad_theme.min(2);
        self.diagonal_bias = self.diagonal_bias.min(2);
        self
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn prompt_style_token(&self) -> &'static str {
        match self.prompt_style {
            1 => "xbox",
            2 => "ps",
            3 => "switch",
            _ => "auto",
        }
    }
}

pub fn load_prefs(root: &Path) -> MobilePrefs {
    let v2 = root.join("mobile-prefs-v2.json");
    if let Ok(text) = fs::read_to_string(&v2) {
        if let Ok(parsed) = serde_json::from_str::<MobilePrefs>(&text) {
            return parsed.normalized();
        }
    }
    let [a, b, c, d] = preferences(root);
    MobilePrefs {
        size_index: a,
        position_index: b,
        opacity_index: c,
        recent: d != 0,
        ..MobilePrefs::default()
    }
    .normalized()
}

pub fn save_prefs(root: &Path, prefs: MobilePrefs) -> io::Result<()> {
    let prefs = prefs.normalized();
    let json = serde_json::to_vec_pretty(&prefs).map_err(io::Error::other)?;
    atomic_write(&root.join("mobile-prefs-v2.json"), &json)?;
    save_preferences(
        root,
        [
            prefs.size_index,
            prefs.position_index,
            prefs.opacity_index,
            u8::from(prefs.recent),
        ],
    )
}

pub fn preferences(root: &Path) -> [u8; 4] {
    match fs::read(root.join("ui-v1")).as_deref() {
        Ok(&[a @ 0..=2, b @ 0..=2, c @ 0..=2, d @ 0..=1]) => [a, b, c, d],
        _ => [1, 0, 1, 0],
    }
}

pub fn save_preferences(root: &Path, values: [u8; 4]) -> io::Result<()> {
    atomic_write(&root.join("ui-v1"), &values)
}

pub fn matches_search(title: &str, platform: &str, ext: &str, hash: &str, query: &str) -> bool {
    let aliases = platforms::find(platform).map_or("nes", |p| p.search_terms);
    let badge = platforms::display_badge(platform, ext);
    query.split_whitespace().all(|word| {
        title.contains(word)
            || platform.contains(word)
            || ext.contains(word)
            || badge.to_ascii_lowercase().contains(word)
            || aliases.contains(word)
            || hash.starts_with(word)
    })
}

pub fn favorite(root: &Path, platform: &str, hash: &str, value: bool) -> io::Result<()> {
    let path = root.join(platform).join(hash).join("favorite");
    if value {
        File::create(path)?.sync_all()
    } else {
        fs::remove_file(path)
    }
}

pub const COVER_W: u32 = 288;
pub const COVER_H: u32 = 192;
pub fn cover(root: &Path, platform: &str, hash: &str) -> Option<Vec<u8>> {
    let dir_cover = root.join(platform).join(hash).join("cover.rgb");
    let path = if dir_cover.is_file() {
        dir_cover
    } else {
        rom_for(root, platform, hash).with_file_name("cover.rgb")
    };
    let size = (COVER_W * COVER_H * 3) as usize;
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(size as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() == size).then_some(bytes)
}

fn write_cover_image(
    root: &Path,
    platform: &str,
    hash: &str,
    img: image::DynamicImage,
) -> Result<Vec<u8>, String> {
    // Crop before downsampling to bound allocations even on extreme aspect ratios.
    let w = img.width().min((img.height() * 3 / 2).max(1));
    let h = img.height().min((img.width() * 2 / 3).max(1));
    let rgb = img
        .crop_imm((img.width() - w) / 2, (img.height() - h) / 2, w, h)
        .resize_exact(COVER_W, COVER_H, image::imageops::FilterType::Triangle)
        .into_rgb8()
        .into_raw();
    let rom_path = rom_for(root, platform, hash);
    let game_dir = root.join(platform).join(hash);
    let target = if game_dir.is_dir() {
        game_dir.join("cover.rgb")
    } else {
        rom_path.with_file_name("cover.rgb")
    };
    let mut file = tempfile::NamedTempFile::new_in(target.parent().unwrap()).map_err(disk)?;
    file.write_all(&rgb).map_err(disk)?;
    file.as_file().sync_all().map_err(disk)?;
    file.persist(target).map_err(|e| disk(e.error))?;
    Ok(rgb)
}

pub fn set_cover(
    root: &Path,
    platform: &str,
    hash: &str,
    source: impl Read,
) -> Result<Vec<u8>, String> {
    const MAX: u64 = 12 * 1024 * 1024;
    let mut bytes = Vec::new();
    source.take(MAX + 1).read_to_end(&mut bytes).map_err(disk)?;
    if bytes.len() as u64 > MAX {
        return Err("封面不能超过 12 MiB".into());
    }
    let mut reader = image::ImageReader::new(io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(disk)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|_| "请选择 4096 像素以内的 PNG 或 JPEG 封面")?;
    write_cover_image(root, platform, hash, img)
}

pub fn set_cover_rgba(
    root: &Path,
    platform: &str,
    hash: &str,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let buf = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "无效的游戏画面尺寸".to_owned())?;
    write_cover_image(root, platform, hash, image::DynamicImage::ImageRgba8(buf))
}

pub fn extract_embedded_cover(root: &Path, platform: &str, hash: &str) -> Option<Vec<u8>> {
    if !retrobox_library::cover_extract::supports_embedded_cover(platform) {
        return None;
    }
    let rom = rom_for(root, platform, hash);
    let png = retrobox_library::cover_extract::extract_cover(platform, &rom)?;
    set_cover(root, platform, hash, io::Cursor::new(png)).ok()
}

#[cfg(test)]
pub fn android_bios_summary(root: &Path) -> (usize, usize, String) {
    android_bios_summary_i18n(root, false)
}

pub fn android_bios_summary_i18n(root: &Path, english: bool) -> (usize, usize, String) {
    let report = BiosReport::inspect(root);
    let files: Vec<_> = report
        .files
        .iter()
        .filter(|f| ANDROID_BIOS_PLATFORMS.contains(&f.platform))
        .collect();
    let req_total = files.iter().filter(|f| f.required).count();
    let req_ok = files
        .iter()
        .filter(|f| f.required && matches!(f.status, BiosFileStatus::Valid { .. }))
        .count();
    let opt_ready: Vec<&str> = files
        .iter()
        .filter(|f| !f.required && matches!(f.status, BiosFileStatus::Valid { .. }))
        .map(|f| f.display_name)
        .collect();
    let summary = if english {
        if opt_ready.is_empty() {
            format!("Required {req_ok}/{req_total} · Optional firmware not imported")
        } else {
            format!(
                "Required {req_ok}/{req_total} · Optional ready: {}",
                opt_ready.join("/")
            )
        }
    } else if opt_ready.is_empty() {
        format!("必需 {req_ok}/{req_total} · 可选固件未导入")
    } else {
        format!("必需 {req_ok}/{req_total} · 已含可选 {}", opt_ready.join("/"))
    };
    (req_ok, req_total, summary)
}

#[cfg(test)]
pub fn inspect_android_bios(root: &Path) -> Vec<AndroidBiosRow> {
    inspect_android_bios_i18n(root, false)
}

pub fn inspect_android_bios_i18n(root: &Path, english: bool) -> Vec<AndroidBiosRow> {
    let report = BiosReport::inspect(root);
    report
        .files
        .into_iter()
        .filter(|f| ANDROID_BIOS_PLATFORMS.contains(&f.platform))
        .map(|f| {
            let role = if f.required {
                if english { "Required" } else { "必需" }
            } else if english {
                "Optional"
            } else {
                "可选"
            };
            let (ready, invalid_size, detail) = match f.status {
                BiosFileStatus::Valid { bytes, .. } => {
                    let size_txt = if bytes < 1024 {
                        format!("{bytes} B")
                    } else {
                        format!("{} KiB", bytes.div_ceil(1024))
                    };
                    let msg = if english {
                        format!("{} · {role} · Ready ({size_txt})", f.display_name)
                    } else {
                        format!("{} · {role} · 已就绪（{size_txt}）", f.display_name)
                    };
                    (true, false, msg)
                }
                BiosFileStatus::InvalidSize { actual, .. } => {
                    let msg = if english {
                        format!(
                            "{} · {role} · Size mismatch ({actual} B)",
                            f.display_name
                        )
                    } else {
                        format!(
                            "{} · {role} · 大小不匹配（当前 {actual} B）",
                            f.display_name
                        )
                    };
                    (false, true, msg)
                }
                BiosFileStatus::Missing => {
                    let note = if f.required {
                        if english {
                            "Required firmware missing"
                        } else {
                            "必需固件未导入"
                        }
                    } else if english {
                        "Optional (built-in HLE available)"
                    } else {
                        "可选固件（可用内置 HLE）"
                    };
                    (false, false, format!("{} · {note}", f.display_name))
                }
            };
            AndroidBiosRow {
                platform: f.platform,
                platform_name: f.display_name,
                name: f.name,
                required: f.required,
                ready,
                invalid_size,
                detail,
            }
        })
        .collect()
}

fn is_ps2_bios_filename(lower: &str) -> bool {
    let ext = lower.rsplit('.').next().unwrap_or("");
    if !matches!(ext, "bin" | "rom" | "mec" | "nvm") {
        return false;
    }
    ext == "mec"
        || ext == "nvm"
        || lower == "bios.bin"
        || lower.starts_with("ps2")
        || lower.starts_with("scph")
        || matches!(
            lower,
            "rom0.bin" | "rom1.bin" | "rom2.bin" | "erom.bin" | "dvd.bin"
        )
}

fn match_android_bios_spec(
    clean: &str,
) -> Option<(&'static retrobox_platform::bios::BiosRequirement, String)> {
    let lower = clean.to_ascii_lowercase();
    for spec in PLATFORM_BIOS {
        if !ANDROID_BIOS_PLATFORMS.contains(&spec.platform) {
            continue;
        }
        for req in spec.requirements {
            if req.directory {
                continue;
            }
            for cand in req.candidates {
                let cand_file = cand.rsplit('/').next().unwrap_or(cand);
                if cand_file.to_ascii_lowercase() == lower {
                    return Some((req, (*cand).to_owned()));
                }
            }
        }
    }
    if ANDROID_BIOS_PLATFORMS.contains(&"ps2") && is_ps2_bios_filename(&lower) {
        if let Some(req) = PLATFORM_BIOS
            .iter()
            .find(|s| s.platform == "ps2")
            .and_then(|s| s.requirements.first())
        {
            return Some((req, format!("pcsx2/bios/{clean}")));
        }
    }
    None
}

pub fn is_known_bios_filename(filename: &str) -> bool {
    let Some(clean) = sanitize_rel_filename(filename) else {
        return false;
    };
    match_android_bios_spec(&clean).is_some()
        || retrobox_library::catalog::is_bios_file(Path::new(&clean))
}

fn stream_bios_to_dest(
    root: &Path,
    canonical: &str,
    clean: &str,
    max_bios: u64,
    sizes: &[u64],
    mut source: impl Read,
) -> Result<String, String> {
    let dest = root.join(canonical);
    let parent = dest.parent().unwrap_or(root);
    fs::create_dir_all(parent).map_err(disk)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(disk)?;
    let mut buf = vec![0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = source.read(&mut buf).map_err(disk)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bios {
            return Err(format!("{clean} 大小无效"));
        }
        tmp.write_all(&buf[..n]).map_err(disk)?;
    }
    if total == 0 {
        return Err(format!("{clean} 大小无效"));
    }
    if !sizes.is_empty() && !sizes.contains(&total) {
        return Err(format!(
            "{clean} 大小不匹配（实际 {total} B，期望 {sizes:?} B）",
        ));
    }
    tmp.as_file().sync_all().map_err(disk)?;
    tmp.persist(&dest).map_err(|e| disk(e.error))?;
    Ok(canonical.to_owned())
}

/// Match `filename` against supported Android platform BIOS/firmware specs and install into `root` (`system_directory`).
/// Returns `Ok(Some(canonical_name))` when imported, `Ok(None)` when unrecognized, or `Err` on size/IO mismatch.
pub fn import_bios_file(
    root: &Path,
    filename: &str,
    source: impl Read,
) -> Result<Option<String>, String> {
    let Some(clean) = sanitize_rel_filename(filename) else {
        return Ok(None);
    };
    let Some((req, canonical)) = match_android_bios_spec(&clean) else {
        return Ok(None);
    };
    let max_bios: u64 = if clean.to_ascii_lowercase().ends_with(".pup") {
        256 * 1024 * 1024
    } else {
        16 * 1024 * 1024
    };
    stream_bios_to_dest(root, &canonical, &clean, max_bios, req.sizes, source).map(Some)
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn import_bios_in_dir(
    root: &Path,
    rel_dir: &str,
    filename: &str,
    source: impl Read,
) -> Result<Option<String>, String> {
    let Some(clean) = sanitize_rel_filename(filename) else {
        return Ok(None);
    };
    if let Some((req, canonical)) = match_android_bios_spec(&clean) {
        let max_bios: u64 = if clean.to_ascii_lowercase().ends_with(".pup") {
            256 * 1024 * 1024
        } else {
            16 * 1024 * 1024
        };
        return stream_bios_to_dest(root, &canonical, &clean, max_bios, req.sizes, source)
            .map(Some);
    }
    let rel_lower = rel_dir.trim().replace('\\', "/").to_ascii_lowercase();
    let lower = clean.to_ascii_lowercase();
    if rel_lower.ends_with("pcsx2/bios")
        && matches!(
            lower.rsplit('.').next(),
            Some("bin" | "rom" | "mec" | "nvm")
        )
    {
        let canonical = format!("pcsx2/bios/{clean}");
        return stream_bios_to_dest(root, &canonical, &clean, 16 * 1024 * 1024, &[], source)
            .map(Some);
    }
    Ok(None)
}

pub fn mark_played(root: &Path, platform: &str, hash: &str) -> io::Result<()> {
    let path = root.join(platform).join(hash).join("played");
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    write!(file, "{}", stamp())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub fn remove(root: &Path, platform: &str, hash: &str) -> io::Result<()> {
    let dir = root.join(platform).join(hash);
    let tombstone = root.join(platform).join(format!(".removed-{hash}"));
    fs::rename(&dir, &tombstone)?;
    // A crash after the rename leaves no visible entry. The next scan retries cleanup.
    let _ = fs::remove_dir_all(tombstone);
    Ok(())
}

/// Remove cached box art across all platforms while keeping ROMs and saves untouched.
pub fn remove_all_covers(root: &Path) -> io::Result<usize> {
    let mut removed = 0usize;
    for plat in platforms::all() {
        let base = root.join(plat.id);
        let Ok(dirs) = fs::read_dir(&base) else {
            continue;
        };
        for entry in dirs.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let hash = entry.file_name().to_string_lossy().into_owned();
            if !valid_hash(&hash) {
                continue;
            }
            let dir_cover = entry.path().join("cover.rgb");
            if dir_cover.is_file() && fs::remove_file(&dir_cover).is_ok() {
                removed += 1;
                continue;
            }
            let rom_cover = rom_for(root, plat.id, &hash).with_file_name("cover.rgb");
            if rom_cover != dir_cover && rom_cover.is_file() && fs::remove_file(&rom_cover).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// Remove all imported game entries (keeping saves, BIOS firmware, and preferences intact).
pub fn remove_all_games(root: &Path) -> io::Result<usize> {
    let mut removed = 0usize;
    for plat in platforms::all() {
        let base = root.join(plat.id);
        let Ok(dirs) = fs::read_dir(&base) else {
            continue;
        };
        for entry in dirs.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let hash = entry.file_name().to_string_lossy().into_owned();
            if valid_hash(&hash) && remove(root, plat.id, &hash).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// Clean orphaned temporary staging folders and broken library directories lacking title/ROM files.
pub fn clean_library(root: &Path) -> io::Result<usize> {
    let mut cleaned = 0usize;
    for plat in platforms::all() {
        let base = root.join(plat.id);
        let Ok(dirs) = fs::read_dir(&base) else {
            continue;
        };
        for entry in dirs.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(".import-") || name.starts_with(".removed-") {
                let res = if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    fs::remove_dir_all(entry.path())
                } else {
                    fs::remove_file(entry.path())
                };
                if res.is_ok() {
                    cleaned += 1;
                }
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir())
                && (!valid_hash(&name) || metadata(&entry.path(), plat.id, name).is_err())
                && fs::remove_dir_all(entry.path()).is_ok()
            {
                cleaned += 1;
            }
        }
    }
    Ok(cleaned)
}

fn bank_bytes(low: u8, high: u8, unit: u64) -> Option<u64> {
    if high == 15 {
        (1_u64 << (low >> 2)).checked_mul(u64::from(2 * (low & 3) + 1))
    } else {
        Some((u64::from(high) * 256 + u64::from(low)) * unit)
    }
}

fn validate_nes_file(header: &[u8], size: u64) -> bool {
    let Some(profile) = platforms::domain_profile("nes") else {
        return false;
    };
    if !(profile.validator)(header) {
        return false;
    }
    let extra = if header[7] & 12 == 8 { header[9] } else { 0 };
    let Some(prg) = bank_bytes(header[4], extra & 15, 16384) else {
        return false;
    };
    let Some(chr) = bank_bytes(header[5], extra >> 4, 8192) else {
        return false;
    };
    let prefix = 16 + if header[6] & 4 != 0 { 512 } else { 0 };
    prg > 0 && prg.saturating_add(chr).saturating_add(prefix) <= size
}

fn validate_rom(
    platform: &str,
    ext: &str,
    head: &[u8],
    size: u64,
    path: Option<&Path>,
) -> bool {
    if head.is_empty() || size > platforms::max_rom_bytes(platform) {
        return false;
    }
    if platform == "nes" {
        if ext == "nes" {
            return head.len() >= 16 && validate_nes_file(head, size);
        }
        return size >= 4096
            && !head.starts_with(b"PK")
            && !head.starts_with(b"7z\xBC\xAF\x27\x1C");
    }
    if platform == "atari2600" {
        return size >= 2048
            && !head.starts_with(b"PK")
            && !head.starts_with(b"7z\xBC\xAF\x27\x1C");
    }
    if platform == "flash" {
        if size < 16 {
            return false;
        }
    } else if platform == "java" {
        if size < 64 {
            return false;
        }
    } else if matches!(platform, "pce" | "n64" | "nds" | "arcade" | "32x") && size < 4096 {
        return false;
    }
    if platform == "32x"
        && (head.starts_with(b"PK") || head.starts_with(b"7z\xBC\xAF\x27\x1C"))
    {
        return false;
    }
    if matches!(platform, "ps1" | "segacd" | "saturn" | "pcfx" | "dreamcast") {
        if platform == "ps1" && ext == "zip" {
            return size >= 22 && head.starts_with(b"PK\x03\x04");
        }
        if ext == "ccd" {
            return head.windows(7).any(|w| w.eq_ignore_ascii_case(b"CloneCD"));
        }
        if !matches!(ext, "cue" | "m3u" | "toc" | "gdi") && size < 4096 {
            return false;
        }
    }
    if platform == "nds" && (head.starts_with(b"PK") || head.starts_with(b"7z\xBC\xAF\x27\x1C")) {
        return false;
    }
    if platform == "psp"
        && ext == "iso"
        && head.get(0x1c..0x20) == Some(&[0xC2, 0x33, 0x9F, 0x3D])
    {
        // Reject GameCube discs masquerading as PSP .iso.
        return false;
    }
    let Some(profile) = platforms::domain_profile(platform) else {
        return false;
    };
    if let Some(p) = path {
        retrobox_domain::platform::valid_lazy_rom_path(profile, p, head)
    } else {
        (profile.validator)(head)
    }
}

fn stream_limit_for_extension(ext: &str) -> u64 {
    let lower = ext.to_ascii_lowercase();
    platforms::all()
        .iter()
        .filter(|p| p.extensions.contains(&lower.as_str()))
        .map(|p| platforms::max_rom_bytes(p.id))
        .max()
        .unwrap_or(LAZY_ROM_LIMIT)
}

fn disk(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::StorageFull {
        "存储空间不足，请清理后重试"
    } else {
        "无法保存游戏，请检查可用空间"
    }
    .to_owned()
}

pub fn import(
    root: &Path,
    name: &str,
    source: impl Read,
    cancelled: impl Fn() -> bool,
) -> Result<(Game, bool), String> {
    let limit = name
        .rsplit_once('.')
        .map_or(LAZY_ROM_LIMIT, |(_, raw_ext)| stream_limit_for_extension(raw_ext));
    import_checked(root, name, source, cancelled, limit, |f, bytes| {
        f.write_all(bytes)
    })
}

fn import_checked(
    root: &Path,
    name: &str,
    mut source: impl Read,
    cancelled: impl Fn() -> bool,
    limit: u64,
    mut write_chunk: impl FnMut(&mut File, &[u8]) -> io::Result<()>,
) -> Result<(Game, bool), String> {
    let (stem, raw_ext) = name.rsplit_once('.').ok_or("请选择受支持的游戏文件")?;
    let ext = raw_ext.to_ascii_lowercase();
    if matches!(ext.as_str(), "cue" | "m3u" | "ccd" | "toc" | "gdi") {
        return Err("多轨或播放列表（.cue/.ccd/.toc/.gdi/.m3u）请点击「扫描文件夹」选择完整光盘目录，或导入 .chd / PS1 .zip".into());
    }
    if ext == "tmd" {
        return Err("Wii U NUS 目录（title.tmd + .app/.h3）请点击「扫描文件夹」选择游戏目录".into());
    }
    let plat = platforms::by_extension(&ext).ok_or(
        "仅支持 .nes/.gb/.gbc/.gba/.smc/.sfc/.md/.gen/.32x/.sms/.gg/.pce/.a26/.ws/.ngp/.nds/.n64/.z64/.v64/.chd/.img/.mdf/.ecm/.iso/.cso/.pbp/.gdi/.cdi/.rvz/.gcm/.3ds/.cci/.cxi/.wua/.wud/.wux/.rpx/.vpk/.pkg/.swf/.jar/.zip/.7z 游戏",
    )?;
    if stem.trim().is_empty() {
        return Err("游戏文件名不能为空".into());
    }
    let title: String = stem
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    let base = root.join(plat.id);
    fs::create_dir_all(&base).map_err(disk)?;
    let staging = tempfile::Builder::new()
        .prefix(".import-")
        .tempdir_in(root)
        .map_err(disk)?;
    let staged_file = staging.path().join(format!("game.{ext}"));
    let mut out = File::create(&staged_file).map_err(disk)?;
    let mut digest = Sha256::new();
    let head_cap = retrobox_domain::platform::ROM_HEAD_BYTES as usize;
    let mut head = Vec::with_capacity(4096);
    let mut bytes = 0_u64;
    let mut buffer = vec![0; 65536];
    loop {
        if cancelled() {
            return Err("已取消导入".into());
        }
        let n = source
            .read(&mut buffer)
            .map_err(|_| "读取失败，请重新选择文件")?;
        if n == 0 {
            break;
        }
        if bytes + n as u64 > limit {
            return Err(if limit >= 1024 * 1024 * 1024 {
                format!("文件超过 {} GiB 上限", limit / (1024 * 1024 * 1024))
            } else {
                "文件超过 128 MiB 上限".into()
            });
        }
        if head.len() < head_cap {
            let take = n.min(head_cap - head.len());
            head.extend_from_slice(&buffer[..take]);
        }
        write_chunk(&mut out, &buffer[..n]).map_err(disk)?;
        digest.update(&buffer[..n]);
        bytes += n as u64;
    }
    out.sync_all().map_err(disk)?;
    drop(out);

    let mut actual_plat = plat;
    if ext == "zip" {
        if let Some(sniffed) = retrobox_domain::platform::sniff_zip_platform(&staged_file) {
            if let Some(found) = platforms::find(sniffed) {
                actual_plat = found;
            } else {
                return Err(format!(
                    "该压缩包属于 {} 平台，当前 Android 版暂不支持",
                    sniffed.to_ascii_uppercase()
                ));
            }
        }
    } else if matches!(ext.as_str(), "chd" | "img" | "mdf" | "ecm" | "iso" | "elf") {
        if let Some(sniffed) = retrobox_domain::platform::profile_for_path(&staged_file) {
            if let Some(found) = platforms::find(sniffed.id) {
                actual_plat = found;
            } else {
                return Err(format!(
                    "该光盘映像属于 {} 平台，当前 Android 版暂不支持",
                    sniffed.display_name
                ));
            }
        } else if matches!(ext.as_str(), "iso" | "elf") {
            return Err(
                "该 .iso / .elf 不是受支持的 PSP / GC / PS2 / Wii U 游戏；多轨光盘（如 Sega CD / PS1 / Saturn / PC-FX）请改用「扫描文件夹」导入 .cue + .iso 或 .chd"
                    .into(),
            );
        } else if ext == "chd" && actual_plat.id == "segacd" {
            // Unrecognized raw/synthetic optical CHD falls back to PS1.
            actual_plat = platforms::find("ps1").unwrap_or(actual_plat);
        }
    }

    if bytes > platforms::max_rom_bytes(actual_plat.id).min(limit) {
        let cap = platforms::max_rom_bytes(actual_plat.id).min(limit);
        return Err(if cap >= 1024 * 1024 * 1024 {
            format!("文件超过 {} GiB 上限", cap / (1024 * 1024 * 1024))
        } else {
            "文件超过 128 MiB 上限".into()
        });
    }
    if !validate_rom(actual_plat.id, &ext, &head, bytes, Some(&staged_file)) {
        return Err(format!(
            "不是有效的 {} 文件，或文件不完整",
            actual_plat.badge
        ));
    }
    let hash = format!("{:x}", digest.finalize());
    let dest_base = root.join(actual_plat.id);
    fs::create_dir_all(&dest_base).map_err(disk)?;
    let dest = dest_base.join(&hash);
    if dest.exists() {
        return metadata(&dest, actual_plat.id, hash)
            .map(|g| (g, false))
            .map_err(disk);
    }
    let mut label = File::create(staging.path().join("title")).map_err(disk)?;
    label.write_all(title.as_bytes()).map_err(disk)?;
    label.sync_all().map_err(disk)?;
    // Windows cannot rename a staging directory with an open child file.
    drop(label);
    if actual_plat.id == "arcade" {
        let setname = arcade_set_stem(stem);
        let mut set_file = File::create(staging.path().join("setname")).map_err(disk)?;
        set_file.write_all(setname.as_bytes()).map_err(disk)?;
        set_file.sync_all().map_err(disk)?;
    }
    if cancelled() {
        return Err("已取消导入".into());
    }
    fs::rename(staging.path(), dest).map_err(disk)?;
    Ok((
        Game {
            platform: actual_plat.id.to_owned(),
            ext,
            hash,
            title,
            bytes,
            played: 0,
            favorite: false,
        },
        true,
    ))
}

/// Import a multi-file disc set (`.cue`/`.ccd`/`.toc` + track files or `.m3u`) into `<disc-platform>/<hash>/disc/`.
pub fn import_disc_set<R: Read>(
    root: &Path,
    entry_name: &str,
    files: Vec<(String, R)>,
    cancelled: impl Fn() -> bool,
) -> Result<(Game, bool), String> {
    let clean_entry = sanitize_rel_filename(entry_name).ok_or("光盘入口文件名无效")?;
    let (stem, raw_ext) = clean_entry.rsplit_once('.').ok_or("光盘入口缺少扩展名")?;
    let entry_ext = raw_ext.to_ascii_lowercase();
    if !matches!(entry_ext.as_str(), "cue" | "m3u" | "ccd" | "toc" | "gdi") {
        return Err("多轨光盘入口需为 .cue / .ccd / .toc / .gdi 或 .m3u".into());
    }
    if stem.trim().is_empty() {
        return Err("游戏文件名不能为空".into());
    }
    let title: String = stem
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    let staging = tempfile::Builder::new()
        .prefix(".import-")
        .tempdir_in(root)
        .map_err(disk)?;
    let disc_dir = staging.path().join("disc");
    fs::create_dir_all(&disc_dir).map_err(disk)?;

    let limit = platforms::max_rom_bytes("dreamcast").max(platforms::max_rom_bytes("ps1"));
    let mut total_bytes = 0_u64;
    let mut entry_head = Vec::with_capacity(4096);
    let mut entry_bytes = 0_u64;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 65536];
    let mut sorted_files = files;
    sorted_files.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));

    let mut saw_entry = false;
    for (rel_name, mut reader) in sorted_files {
        if cancelled() {
            return Err("已取消导入".into());
        }
        let clean = sanitize_rel_filename(&rel_name).ok_or("光盘附属文件名无效")?;
        let is_entry = clean.eq_ignore_ascii_case(&clean_entry);
        let out_name = if is_entry { &clean_entry } else { &clean };
        let out_path = disc_dir.join(out_name);
        let mut out = File::create(&out_path).map_err(disk)?;
        digest.update(&(out_name.len() as u32).to_le_bytes());
        digest.update(out_name.as_bytes());
        let mut file_bytes = 0u64;
        loop {
            if cancelled() {
                return Err("已取消导入".into());
            }
            let n = reader
                .read(&mut buffer)
                .map_err(|_| "读取光盘文件失败，请重新选择")?;
            if n == 0 {
                break;
            }
            if total_bytes + n as u64 > limit {
                return Err("光盘总大小超过上限".into());
            }
            if is_entry && entry_head.len() < 4096 {
                let take = n.min(4096 - entry_head.len());
                entry_head.extend_from_slice(&buffer[..take]);
            }
            out.write_all(&buffer[..n]).map_err(disk)?;
            digest.update(&buffer[..n]);
            total_bytes += n as u64;
            file_bytes += n as u64;
        }
        out.sync_all().map_err(disk)?;
        if is_entry {
            saw_entry = true;
            entry_bytes = file_bytes;
        }
    }
    let sniffed_plat = if saw_entry {
        retrobox_domain::platform::profile_for_path(&disc_dir.join(&clean_entry))
    } else {
        None
    };
    let target_plat = match sniffed_plat {
        Some(p) if matches!(p.id, "ps1" | "segacd" | "saturn" | "pcfx" | "dreamcast") => p.id,
        Some(p) if platforms::find(p.id).is_none() => {
            return Err(format!(
                "该光盘目录属于 {} 平台，当前 Android 版暂不支持",
                p.display_name
            ));
        }
        _ if entry_ext == "gdi" => "dreamcast",
        _ => "ps1",
    };
    if total_bytes > platforms::max_rom_bytes(target_plat) {
        return Err("光盘总大小超过平台上限".into());
    }
    if !saw_entry
        || !validate_rom(
            target_plat,
            &entry_ext,
            &entry_head,
            entry_bytes,
            Some(&disc_dir.join(&clean_entry)),
        )
    {
        return Err("不是有效的光盘目录或缺少入口文件".into());
    }
    let hash = format!("{:x}", digest.finalize());
    let base = root.join(target_plat);
    fs::create_dir_all(&base).map_err(disk)?;
    let dest = base.join(&hash);
    if dest.exists() {
        return metadata(&dest, target_plat, hash)
            .map(|g| (g, false))
            .map_err(disk);
    }
    atomic_write(&staging.path().join("title"), title.as_bytes()).map_err(disk)?;
    atomic_write(&staging.path().join("entry"), clean_entry.as_bytes()).map_err(disk)?;
    if cancelled() {
        return Err("已取消导入".into());
    }
    fs::rename(staging.path(), dest).map_err(disk)?;
    Ok((
        Game {
            platform: target_plat.to_owned(),
            ext: entry_ext,
            hash,
            title,
            bytes: total_bytes,
            played: 0,
            favorite: false,
        },
        true,
    ))
}

/// Import a directory-based title bundle (Wii U Loadiine/NUS or PS Vita unpacked directory)
/// into `<root>/<platform>/<hash>/bundle/...` with `entry` holding the relative entrypoint path.
pub fn import_title_bundle<R: Read>(
    root: &Path,
    platform: &str,
    title: &str,
    entry_rel: &str,
    mut files: Vec<(String, R)>,
    cancelled: impl Fn() -> bool,
) -> Result<(Game, bool), String> {
    if !matches!(platform, "wiiu" | "psv") {
        return Err(format!("平台 {platform} 不支持目录标题导入"));
    }
    let clean_entry = sanitize_rel_subpath(entry_rel).ok_or("游戏目录入口路径无效")?;
    let entry_ext = clean_entry
        .rsplit('.')
        .next()
        .unwrap_or(if platform == "psv" { "bin" } else { "rpx" })
        .to_ascii_lowercase();
    let clean_title: String = title
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    let clean_title = if clean_title.is_empty() {
        platform.to_ascii_uppercase()
    } else {
        clean_title
    };
    let staging = tempfile::Builder::new()
        .prefix(".import-")
        .tempdir_in(root)
        .map_err(disk)?;
    let bundle_dir = staging.path().join("bundle");
    fs::create_dir_all(&bundle_dir).map_err(disk)?;

    let limit = platforms::max_rom_bytes(platform);
    let mut total_bytes = 0u64;
    let mut digest = Sha256::new();
    digest.update(platform.as_bytes());
    let mut buf = vec![0u8; 65536];
    files.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));

    let mut saw_entry = false;
    for (rel, mut reader) in files {
        if cancelled() {
            return Err("已取消导入".into());
        }
        let clean_rel = sanitize_rel_subpath(&rel).ok_or("目录包含非法相对路径")?;
        if clean_rel.eq_ignore_ascii_case(&clean_entry) {
            saw_entry = true;
        }
        let mut out_path = bundle_dir.clone();
        for seg in clean_rel.split('/') {
            out_path.push(seg);
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(disk)?;
        }
        let mut out = File::create(&out_path).map_err(disk)?;
        digest.update(&(clean_rel.len() as u32).to_le_bytes());
        digest.update(clean_rel.as_bytes());
        loop {
            if cancelled() {
                return Err("已取消导入".into());
            }
            let n = reader.read(&mut buf).map_err(|_| "读取游戏目录失败")?;
            if n == 0 {
                break;
            }
            total_bytes = total_bytes.saturating_add(n as u64);
            if total_bytes > limit {
                return Err("游戏目录大小超过上限".into());
            }
            out.write_all(&buf[..n]).map_err(disk)?;
            digest.update(&buf[..n]);
        }
        out.sync_all().map_err(disk)?;
    }
    if !saw_entry {
        return Err("游戏目录缺少入口文件".into());
    }
    let hash = format!("{:x}", digest.finalize());
    let base = root.join(platform);
    fs::create_dir_all(&base).map_err(disk)?;
    let dest = base.join(&hash);
    if dest.exists() {
        return metadata(&dest, platform, hash)
            .map(|g| (g, false))
            .map_err(disk);
    }
    atomic_write(&staging.path().join("title"), clean_title.as_bytes()).map_err(disk)?;
    atomic_write(&staging.path().join("entry"), clean_entry.as_bytes()).map_err(disk)?;
    if cancelled() {
        return Err("已取消导入".into());
    }
    fs::rename(staging.path(), dest).map_err(disk)?;
    Ok((
        Game {
            platform: platform.to_owned(),
            ext: entry_ext,
            hash,
            title: clean_title,
            bytes: total_bytes,
            played: 0,
            favorite: false,
        },
        true,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    fn select_home_recent_game_indices(games: &[Game], limit: usize) -> Vec<usize> {
        retrobox_domain::recent::select_home_recent_indices(games, limit, |game| {
            retrobox_domain::recent::HomeRecentMeta {
                platform: &game.platform,
                title: &game.title,
                last_played: game.played,
                updated_at: 0,
                unique_hint: &game.hash,
                numbered_duplicate: retrobox_domain::recent::has_numbered_duplicate_title(
                    &game.title,
                ),
            }
        })
    }
    fn sample() -> Vec<u8> {
        let mut data = vec![0; 16400];
        data[..5].copy_from_slice(b"NES\x1a\x01");
        data
    }

    #[test]
    fn library_search_rename_and_settings_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let g = import(root, "star.nes", &sample()[..], || false).unwrap().0;
        assert!(rename(root, "nes", &g.hash, "  ").is_err());
        assert!(rename(root, "nes", &g.hash, "bad\nname").is_err());
        rename(root, "nes", &g.hash, "  光明 DX  ").unwrap();
        let game = scan(root).unwrap().pop().unwrap();
        assert_eq!(game.title, "光明 DX");
        assert_eq!(game.hash, g.hash);
        assert!(matches_search(
            &game.title.to_lowercase(),
            &game.platform,
            &game.ext,
            &game.hash,
            "nes  光明 dx"
        ));
        assert!(matches_search(
            "title", "nes", "nes", &g.hash, &g.hash[..8]
        ));
        assert!(!matches_search("title", "nes", "nes", &g.hash, "nes xyz"));
        assert_eq!(preferences(root), [1, 0, 1, 0]);
        save_preferences(root, [2, 1, 0, 1]).unwrap();
        assert_eq!(preferences(root), [2, 1, 0, 1]);
        fs::write(root.join("ui-v1"), [3, 1, 2, 1]).unwrap();
        assert_eq!(preferences(root), [1, 0, 1, 0]);
    }

    #[test]
    fn artwork_and_favorite_survive_restart_and_invalid_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let g = import(root, "star.nes", &sample()[..], || false).unwrap().0;
        favorite(root, "nes", &g.hash, true).unwrap();
        assert!(scan(root).unwrap()[0].favorite);
        let mut png = io::Cursor::new(Vec::new());
        image::RgbImage::new(32, 24)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let pixels = set_cover(root, "nes", &g.hash, png.get_ref().as_slice()).unwrap();
        assert!(set_cover(root, "nes", &g.hash, &b"invalid"[..]).is_err());
        assert_eq!(cover(root, "nes", &g.hash), Some(pixels));
        favorite(root, "nes", &g.hash, false).unwrap();
        assert!(!scan(root).unwrap()[0].favorite);
    }

    #[test]
    fn content_identity_recents_and_removal_survive_rescan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bytes = sample();
        let add = |name, data| import(root, name, data, || false).unwrap();
        let (first, new) = add("same.NES", &bytes[..]);
        assert!(new);
        assert_eq!(first.hash, retrobox_domain::save::hash_bytes(&bytes));
        assert!(!add("renamed.nes", &bytes[..]).1);
        let mut other = bytes.clone();
        other[42] = 42;
        let second = add("same.NES", &other[..]).0;
        assert_eq!(fs::read(rom(root, &first.hash)).unwrap(), sample());
        mark_played(root, "nes", &second.hash).unwrap();
        let games = scan(root).unwrap();
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].hash, second.hash);
        assert!(games[0].played > 0);
        // 主页「最近游玩」去重：两个同平台同名 NES 副本只保留最新游玩的 second
        assert_eq!(
            select_home_recent_game_indices(&games, retrobox_domain::recent::HOME_RECENT_LIMIT),
            vec![0]
        );
        // 主页最多展示 20 条，不随库规模无限增长
        let many: Vec<Game> = (0..35)
            .map(|i| Game {
                platform: "nes".into(),
                ext: "nes".into(),
                hash: format!("{i:064x}"),
                title: format!("Game {i:02}"),
                bytes: 16384,
                played: 100 + i as u128,
                favorite: false,
            })
            .collect();
        let capped =
            select_home_recent_game_indices(&many, retrobox_domain::recent::HOME_RECENT_LIMIT);
        assert_eq!(capped.len(), 20);
        assert_eq!(capped[0], 34);
        assert_eq!(capped[19], 15);
        fs::write(root.join("save"), b"keep").unwrap();
        remove(root, "nes", &second.hash).unwrap();
        assert_eq!(scan(root).unwrap(), vec![first]);
        assert_eq!(fs::read(root.join("save")).unwrap(), b"keep");
    }

    #[test]
    fn rejects_spoofs_truncation_and_oversized_streams() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut data = sample();
        assert!(import(root, "x.zip", &data[..], || false).is_err());
        assert!(import(root, "x.nes", &data[..16384], || false).is_err());
        assert!(import_checked(root, "x.nes", &data[..], || false, 16384, |_, _| Ok(())).is_err());
        data[0] = 0;
        assert!(import(root, "x.nes", &data[..], || false).is_err());
        assert_eq!(fs::read_dir(root.join("nes")).unwrap().count(), 0);
    }

    #[test]
    fn cancellation_full_disk_and_crash_leave_no_partial_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let data = sample();
        let calls = Cell::new(false);
        assert!(import(root, "x.nes", &data[..], || calls.replace(true)).is_err());
        let failure = import_checked(
            root,
            "x.nes",
            &data[..],
            || false,
            LAZY_ROM_LIMIT,
            |file, b| {
                file.write_all(&b[..8])?;
                Err(io::ErrorKind::StorageFull.into())
            },
        )
        .unwrap_err();
        assert!(failure.contains("空间不足"));
        assert_eq!(fs::read_dir(root.join("nes")).unwrap().count(), 0);
        fs::create_dir(root.join("nes/.import-crash")).unwrap();
        assert!(scan(root).unwrap().is_empty());
        assert_eq!(fs::read_dir(root.join("nes")).unwrap().count(), 0);
    }

    #[test]
    fn trainer_and_nes2_bank_sizes_are_checked() {
        let mut h = [0; 16];
        h[..5].copy_from_slice(b"NES\x1a\x01");
        h[6] = 4;
        assert!(!validate_nes_file(&h, 16400));
        assert!(validate_nes_file(&h, 16912));
        h[7] = 8;
        h[9] = 15;
        h[4] = 14 << 2;
        assert!(validate_nes_file(&h, 16912));
        h[4] = 255;
        assert!(!validate_nes_file(&h, LAZY_ROM_LIMIT));
    }

    #[test]
    fn imports_and_scans_all_planned_handheld_and_classic_platforms() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut gbc = vec![0u8; 32768];
        // Pan Docs Nintendo logo at 0x104..0x134
        gbc[0x104..0x134].copy_from_slice(&[
            0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B, 0x03, 0x73, 0x00, 0x83, 0x00, 0x0C,
            0x00, 0x0D, 0x00, 0x08, 0x11, 0x1F, 0x88, 0x89, 0x00, 0x0E, 0xDC, 0xCC, 0x6E, 0xE6,
            0xDD, 0xDD, 0xD9, 0x99, 0xBB, 0xBB, 0x67, 0x63, 0x6E, 0x0E, 0xEC, 0xCC, 0xDD, 0xDC,
            0x99, 0x9F, 0xBB, 0xB9, 0x33, 0x3E,
        ]);
        let (g_gbc, added) = import(root, "Link.gbc", &gbc[..], || false).unwrap();
        assert!(added);
        assert_eq!(g_gbc.platform, "gb");
        assert_eq!(g_gbc.ext, "gbc");
        assert!(import(root, "bad.gb", &vec![0u8; 4096][..], || false).is_err());

        for (file, plat, size) in [
            ("Advance.gba", "gba", 8192),
            ("SuperDemo.sfc", "snes", 8192),
            ("MegaTest.md", "megadrive", 8192),
            ("MasterDemo.sms", "sms", 8192),
            ("GearDemo.gg", "gg", 8192),
            ("HuCard.pce", "pce", 8192),
            ("Combat.a26", "atari2600", 2048),
            ("Swan.wsc", "wonderswan", 8192),
            ("Pocket.ngpc", "ngp", 8192),
            ("TouchScreen.nds", "nds", 8192),
        ] {
            let rom_data = vec![0xAA; size];
            let (game, added) = import(root, file, &rom_data[..], || false).unwrap();
            assert!(added);
            assert_eq!(game.platform, plat);
        }
        assert!(import(root, "disc.cue", &b"FILE game.bin BINARY\n"[..], || false).is_err());
        assert!(import(root, "tiny.nds", &vec![0u8; 512][..], || false).is_err());
        let mut fake_nds = vec![0u8; 8192];
        fake_nds[..4].copy_from_slice(b"PK\x03\x04");
        assert!(import(root, "archive.nds", &fake_nds[..], || false).is_err());
        let list = scan(root).unwrap();
        assert_eq!(list.len(), 11);
        assert!(matches_search("link", "gb", "gbc", &g_gbc.hash, "gbc"));

        let mut arc = vec![0u8; 8192];
        arc[..4].copy_from_slice(b"PK\x03\x04");
        let (arcade, _) = import(root, "mslug.zip", &arc[..], || false).unwrap();
        assert_eq!(arcade.platform, "arcade");
        rename(root, "arcade", &arcade.hash, "合金弹头").unwrap();
        let (launch_arc, _guard) = launch_rom_path(root, "arcade", &arcade.hash).unwrap();
        assert_eq!(
            launch_arc.file_name().and_then(|n| n.to_str()),
            Some("mslug.zip")
        );
        assert!(import(root, "bad.zip", &vec![0u8; 8192][..], || false).is_err());

        let mut chd = vec![0u8; 8192];
        chd[..8].copy_from_slice(b"MComprHD");
        let (ps1, _) = import(root, "TestDisc.chd", &chd[..], || false).unwrap();
        assert_eq!(ps1.platform, "ps1");
        let mut hdd_chd = vec![0u8; 8192];
        hdd_chd[..8].copy_from_slice(b"MComprHD");
        hdd_chd[8..12].copy_from_slice(&124u32.to_be_bytes());
        hdd_chd[12..16].copy_from_slice(&5u32.to_be_bytes());
        hdd_chd[48..56].copy_from_slice(&124u64.to_be_bytes());
        hdd_chd[124..128].copy_from_slice(b"GDDD");
        assert!(import(root, "ArcadeHdd.chd", &hdd_chd[..], || false).is_err());

        let mut z64 = vec![0u8; 8192];
        z64[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let (n64, _) = import(root, "CubeDemo.z64", &z64[..], || false).unwrap();
        assert_eq!(n64.platform, "n64");
        assert!(import(root, "bad.z64", &vec![0u8; 8192][..], || false).is_err());

        let mut cso = vec![0u8; 8192];
        cso[..4].copy_from_slice(b"CISO");
        let (psp, _) = import(root, "Sample.cso", &cso[..], || false).unwrap();
        assert_eq!(psp.platform, "psp");

        let mut gc_iso = vec![0u8; 8192];
        gc_iso[0x1c..0x20].copy_from_slice(&[0xC2, 0x33, 0x9F, 0x3D]);
        let (gc, _) = import(root, "GameCube.iso", &gc_iso[..], || false).unwrap();
        assert_eq!(gc.platform, "gc");
        assert!(import(root, "WiiU.wux", &vec![0u8; 8192][..], || false).is_err());
    }

    #[test]
    fn phase1_prefs_ps1_zip_multidisc_and_bios_import_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // 1. MobilePrefs migration from ui-v1 and round-trip
        fs::write(root.join("ui-v1"), [2, 1, 0, 1]).unwrap();
        let migrated = load_prefs(root);
        assert_eq!(migrated.size_index, 2);
        assert_eq!(migrated.position_index, 1);
        assert_eq!(migrated.opacity_index, 0);
        assert!(migrated.recent);
        assert!(migrated.cover_auto);
        assert!(migrated.landscape);
        assert_eq!(migrated.volume, 100);
        assert!(!migrated.muted);
        let updated = MobilePrefs {
            cover_auto: false,
            volume: 65,
            muted: true,
            landscape: false,
            ..migrated
        };
        save_prefs(root, updated).unwrap();
        assert_eq!(load_prefs(root), updated);
        // 新版全屏与虚拟手柄默认项向后兼容老 JSON（缺失字段回落推荐默认）
        fs::write(
            root.join("mobile-prefs-v2.json"),
            r#"{"size_index":1,"landscape":true,"deadzone_pct":20}"#,
        )
        .unwrap();
        let legacy_json = load_prefs(root);
        assert!(legacy_json.fullscreen_overlay);
        assert!(!legacy_json.avoid_cutout);
        assert!(legacy_json.auto_hide_pad);
        assert_eq!(legacy_json.screen_fill_mode, 0);
        assert!(legacy_json.floating_stick);
        assert!(!legacy_json.claw_shoulders);
        assert!(legacy_json.chord_bridge);
        assert_eq!(legacy_json.haptic_level, 1);
        assert!(legacy_json.idle_fade);
        assert_eq!(legacy_json.pad_theme, 1);
        assert_eq!(legacy_json.diagonal_bias, 1);
        save_prefs(
            root,
            MobilePrefs {
                fullscreen_overlay: false,
                avoid_cutout: true,
                auto_hide_pad: false,
                screen_fill_mode: 9,
                floating_stick: false,
                claw_shoulders: true,
                chord_bridge: false,
                haptic_level: 9,
                idle_fade: false,
                pad_theme: 9,
                diagonal_bias: 9,
                ..legacy_json
            },
        )
        .unwrap();
        let clamped_new = load_prefs(root);
        assert!(!clamped_new.fullscreen_overlay);
        assert!(clamped_new.avoid_cutout);
        assert!(!clamped_new.auto_hide_pad);
        assert_eq!(clamped_new.screen_fill_mode, 3);
        assert!(!clamped_new.floating_stick);
        assert!(clamped_new.claw_shoulders);
        assert!(!clamped_new.chord_bridge);
        assert_eq!(clamped_new.haptic_level, 2);
        assert!(!clamped_new.idle_fade);
        assert_eq!(clamped_new.pad_theme, 2);
        assert_eq!(clamped_new.diagonal_bias, 2);
        cleanup_stale_sessions(root);

        // 2. PS1 .zip sniffing routes to ps1 instead of arcade
        let mut zip_buf = io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut zip_buf);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("Biohazard 3.cue", opts).unwrap();
            zw.write_all(b"FILE \"Biohazard 3.bin\" BINARY\n  TRACK 01 MODE2/2352\n")
                .unwrap();
            zw.start_file("Biohazard 3.bin", opts).unwrap();
            zw.write_all(&vec![0u8; 8192]).unwrap();
            zw.finish().unwrap();
        }
        let (ps1_zip, added) = import(root, "生化危机3.zip", zip_buf.get_ref().as_slice(), || false).unwrap();
        assert!(added);
        assert_eq!(ps1_zip.platform, "ps1");
        assert_eq!(ps1_zip.ext, "zip");
        assert!(rom_for(root, "ps1", &ps1_zip.hash).ends_with("game.zip"));

        // 3. Multi-disc .m3u + .cue + .bin import
        let m3u_text = "# multi-disc\nDisc 1.cue\nDisc 2.cue\n";
        let cue1 = "FILE \"Disc 1.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n";
        let cue2 = "FILE \"Disc 2.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n";
        assert_eq!(parse_m3u_entries(m3u_text), vec!["Disc 1.cue", "Disc 2.cue"]);
        assert_eq!(parse_cue_referenced_files(cue1), vec!["Disc 1.bin"]);
        let bin1 = vec![0x11u8; 4096];
        let bin2 = vec![0x22u8; 4096];
        let files: Vec<(String, &[u8])> = vec![
            ("Game.m3u".into(), m3u_text.as_bytes()),
            ("Disc 1.cue".into(), cue1.as_bytes()),
            ("Disc 2.cue".into(), cue2.as_bytes()),
            ("Disc 1.bin".into(), &bin1),
            ("Disc 2.bin".into(), &bin2),
        ];
        let (multi, added) = import_disc_set(root, "Game.m3u", files, || false).unwrap();
        assert!(added);
        assert_eq!(multi.platform, "ps1");
        assert_eq!(multi.ext, "m3u");
        assert!(rom_for(root, "ps1", &multi.hash).ends_with("disc/Game.m3u"));

        // 4. Screenshot RGBA cover capture
        let rgba = vec![0xAAu8; 64 * 64 * 4];
        let cover_rgb = set_cover_rgba(root, "ps1", &multi.hash, &rgba, 64, 64).unwrap();
        assert_eq!(cover(root, "ps1", &multi.hash), Some(cover_rgb));

        // 5. BIOS import validation, filename matching & summary
        assert!(is_known_bios_filename("SCPH5501.BIN"));
        assert!(is_known_bios_filename("neogeo.zip"));
        assert!(!is_known_bios_filename("mslug.zip"));
        assert_eq!(import_bios_file(root, "random.txt", &b"hello"[..]).unwrap(), None);
        assert!(import_bios_file(root, "scph5501.bin", &b"too-short"[..]).is_err());
        let psx_bios = vec![0x5Au8; 524_288];
        assert_eq!(
            import_bios_file(root, "SCPH5501.BIN", &psx_bios[..]).unwrap(),
            Some("scph5501.bin".to_owned())
        );
        let (_, _, summary) = android_bios_summary(root);
        assert!(summary.contains("PS1"), "summary={summary}");

        // 6. Arcade setname lookup & embedded cover fallback
        let mut arc = vec![0u8; 8192];
        arc[..4].copy_from_slice(b"PK\x03\x04");
        let (arcade, _) = import(root, "kof97.zip", &arc[..], || false).unwrap();
        assert_eq!(setname_for(root, "arcade", &arcade.hash).as_deref(), Some("kof97"));
        assert_eq!(extract_embedded_cover(root, "arcade", &arcade.hash), None);
    }

    #[test]
    fn phase2a_classic_cores_optical_sniffing_mame_chd_and_bios_audit_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // 1. 32X cartridge import
        let s32x = vec![0xABu8; 8192];
        let (g32x, added) = import(root, "Knuckles Chaotix.32x", &s32x[..], || false).unwrap();
        assert!(added);
        assert_eq!(g32x.platform, "32x");
        assert_eq!(g32x.ext, "32x");

        // 2. Sega CD / Saturn / PC-FX multi-file cue+bin sniffing
        for (plat, magic, entry) in [
            ("segacd", &b"SEGADISCSYSTEM"[..], "Sonic CD.cue"),
            ("saturn", &b"SEGA SEGASATURN"[..], "Panzer Dragoon.cue"),
            ("pcfx", &b"PC-FX:Hu_CD-ROM"[..], "Battle Heat.cue"),
        ] {
            let bin_name = "track01.bin";
            let cue = format!("FILE \"{bin_name}\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n");
            let mut bin = vec![0u8; 4096];
            bin[..magic.len()].copy_from_slice(magic);
            let bundle: Vec<(String, &[u8])> = vec![
                (entry.to_owned(), cue.as_bytes()),
                (bin_name.to_owned(), &bin),
            ];
            let (game, added) = import_disc_set(root, entry, bundle, || false).unwrap();
            assert!(added);
            assert_eq!(game.platform, plat, "sniffed {plat}");
            assert_eq!(game.ext, "cue");
            assert!(rom_for(root, plat, &game.hash).ends_with(format!("disc/{entry}")));
        }

        // 3. MAME 2003-Plus arcade companion CHD staging in launch_rom_path
        let mut arc = vec![0u8; 8192];
        arc[..4].copy_from_slice(b"PK\x03\x04");
        let (kinst, _) = import(root, "kinst.zip", &arc[..], || false).unwrap();
        let mut chd = vec![0u8; 4096];
        chd[..8].copy_from_slice(b"MComprHD");
        attach_arcade_chd(root, &kinst.hash, "kinst.chd", &chd[..], || false).unwrap();
        let (launch, _guard) = launch_rom_path(root, "arcade", &kinst.hash).unwrap();
        assert_eq!(launch.file_name().and_then(|n| n.to_str()), Some("kinst.zip"));
        assert!(launch.parent().unwrap().join("kinst").join("kinst.chd").is_file());

        // 4. Structured interactive BIOS audit rows
        let rows_before = inspect_android_bios(root);
        assert!(rows_before.iter().any(|r| r.platform == "saturn" && r.required && !r.ready));
        assert!(rows_before.iter().any(|r| r.platform == "pcfx" && r.required && !r.ready));
        assert!(rows_before.iter().any(|r| r.platform == "segacd" && r.required && !r.ready));
        let pcfx_bios = vec![0x11u8; 1_048_576];
        assert_eq!(
            import_bios_file(root, "pcfx.rom", &pcfx_bios[..]).unwrap(),
            Some("pcfx.rom".to_owned())
        );
        let rows_after = inspect_android_bios(root);
        assert!(rows_after.iter().any(|r| r.platform == "pcfx" && r.ready));

        // 5. MobilePrefs::arcade_core & Batch 2C input prefs persistence + clamp
        let prefs = MobilePrefs {
            arcade_core: 99,
            deadzone_pct: 99,
            prompt_style: 99,
            ps_swap: true,
            rumble_enabled: false,
            motion_enabled: false,
            stick_motion: false,
            is_english: true,
            ..MobilePrefs::default()
        };
        save_prefs(root, prefs).unwrap();
        let loaded = load_prefs(root);
        assert_eq!(loaded.arcade_core, 2);
        assert_eq!(loaded.deadzone_pct, 50);
        assert_eq!(loaded.prompt_style, 3);
        assert!(loaded.ps_swap);
        assert!(!loaded.rumble_enabled);
        assert!(!loaded.motion_enabled);
        assert!(!loaded.stick_motion);
        assert!(loaded.is_english);
        assert_eq!(loaded.prompt_style_token(), "switch");

        let (_ok_en, _tot_en, summary_en) = android_bios_summary_i18n(root, true);
        assert!(summary_en.starts_with("Required "));
        let rows_en = inspect_android_bios_i18n(root, true);
        assert!(rows_en.iter().any(|r| r.detail.contains("Ready")));
    }

    #[test]
    fn phase3a_3d_cores_gdi_gc_iso_and_bios_audit_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // 1. Dreamcast .gdi multi-file bundle import & rom_for resolution
        let gdi = "1\n1 0 4 2352 track01.bin 0\n";
        let mut track01 = vec![0u8; 4096];
        track01[..15].copy_from_slice(b"SEGA SEGAKATANA");
        assert_eq!(parse_gdi_referenced_files(gdi), vec!["track01.bin".to_owned()]);
        let (dc_game, added) = import_disc_set(
            root,
            "Sonic Adventure.gdi",
            vec![
                ("Sonic Adventure.gdi".to_owned(), gdi.as_bytes()),
                ("track01.bin".to_owned(), &track01),
            ],
            || false,
        )
        .unwrap();
        assert!(added);
        assert_eq!(dc_game.platform, "dreamcast");
        assert_eq!(dc_game.ext, "gdi");
        assert!(rom_for(root, "dreamcast", &dc_game.hash).ends_with("disc/Sonic Adventure.gdi"));

        // 2. GameCube .iso magic disambiguation vs PSP .iso, and reject Sega CD/non-PSP .iso masquerading as PSP
        let mut gc_iso = vec![0u8; 4096];
        gc_iso[0x1C..0x20].copy_from_slice(&[0xC2, 0x33, 0x9F, 0x3D]);
        let (gc_game, added) = import(root, "Melee.iso", &gc_iso[..], || false).unwrap();
        assert!(added);
        assert_eq!(gc_game.platform, "gc");
        assert_eq!(gc_game.ext, "iso");

        let mut scd_iso = vec![0u8; 0x9000];
        scd_iso[..14].copy_from_slice(b"SEGADISCSYSTEM");
        assert!(import(root, "BADAPPLE.ISO", &scd_iso[..], || false).is_err());

        // 3. Nintendo 3DS .3ds NCSD import
        let mut ncsd = vec![0u8; 8192];
        ncsd[0x100..0x104].copy_from_slice(b"NCSD");
        let (ds3_game, added) = import(root, "Ocarina3D.3ds", &ncsd[..], || false).unwrap();
        assert!(added);
        assert_eq!(ds3_game.platform, "3ds");
        assert_eq!(ds3_game.ext, "3ds");

        // 4. Dreamcast & 3DS firmware entries appear in interactive BIOS audit
        assert_eq!(
            import_bios_in_dir(root, "bios/pcsx2/bios", "japan_v220.bin", &[0x78u8; 1024][..])
                .unwrap(),
            Some("pcsx2/bios/japan_v220.bin".to_owned())
        );
        let rows = inspect_android_bios_i18n(root, true);
        assert!(rows.iter().any(|r| r.platform == "dreamcast"));
        assert!(rows.iter().any(|r| r.platform == "3ds"));
        assert!(rows.iter().any(|r| r.platform == "ps2" && r.required));
        assert!(rows.iter().any(|r| r.platform == "psv" && r.required));
        assert!(rows.iter().any(|r| r.platform == "wiiu" && !r.required));
    }

    #[test]
    fn parity_platforms_import_sniffing_title_bundles_and_bios_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // 1. Flash SWF & J2ME JAR
        let mut swf = b"FWS\x09".to_vec();
        swf.extend_from_slice(&[0u8; 64]);
        let (f_game, added) = import(root, "kof18.swf", &swf[..], || false).unwrap();
        assert!(added);
        assert_eq!(f_game.platform, "flash");
        assert_eq!(f_game.ext, "swf");

        let mut jar = vec![0u8; 4096];
        jar[..4].copy_from_slice(b"PK\x03\x04");
        let (j_game, added) = import(root, "midlet.jar", &jar[..], || false).unwrap();
        assert!(added);
        assert_eq!(j_game.platform, "java");
        assert_eq!(j_game.ext, "jar");

        // 2. PSV VPK + decrypted folder bundle
        let mut vpk = vec![0u8; 256];
        vpk[..4].copy_from_slice(b"PK\x03\x04");
        let (vpk_game, _) = import(root, "Homebrew.vpk", &vpk[..], || false).unwrap();
        assert_eq!(vpk_game.platform, "psv");

        let (psv_dir_game, _) = import_title_bundle(
            root,
            "psv",
            "Ys Origin",
            "eboot.bin",
            vec![
                ("eboot.bin".to_owned(), &b"SCE\0\x01\x02\x03\x04"[..]),
                ("sce_sys/param.sfo".to_owned(), &b"\x00PSF"[..]),
            ],
            || false,
        )
        .unwrap();
        assert_eq!(psv_dir_game.platform, "psv");
        assert!(rom_for(root, "psv", &psv_dir_game.hash).ends_with("bundle/eboot.bin"));

        // 3. Wii U Loadiine title bundle
        let (wiiu_game, _) = import_title_bundle(
            root,
            "wiiu",
            "Wind Waker HD",
            "code/game.rpx",
            vec![
                ("code/game.rpx".to_owned(), &b"\x7fELF"[..]),
                ("meta/meta.xml".to_owned(), &b"<menu/>"[..]),
            ],
            || false,
        )
        .unwrap();
        assert_eq!(wiiu_game.platform, "wiiu");
        assert_eq!(wiiu_game.ext, "rpx");
        assert!(rom_for(root, "wiiu", &wiiu_game.hash).ends_with("bundle/code/game.rpx"));

        // 4. PS2 BOOT2 ISO disambiguation vs PSP/GC
        let mut ps2_iso = vec![0u8; 48 * 1024];
        ps2_iso[0x8000..0x8013].copy_from_slice(b"\x01CD001\x01\x00PLAYSTATION");
        let root_rec = 0x8000 + 156;
        ps2_iso[root_rec] = 34;
        ps2_iso[root_rec + 2..root_rec + 6].copy_from_slice(&18u32.to_le_bytes());
        ps2_iso[root_rec + 10..root_rec + 14].copy_from_slice(&2048u32.to_le_bytes());
        // Root directory at sector 18 (0x9000): ISO9660 record pointing to SYSTEM.CNF at sector 19 (0x9800)
        let de = 18 * 2048;
        let cnf_bytes = b"BOOT2 = cdrom0:\\SLUS_200.62;1\r\n";
        let name = b"SYSTEM.CNF;1";
        ps2_iso[de] = (33 + name.len() + (name.len() % 2 == 0) as usize) as u8;
        ps2_iso[de + 2..de + 6].copy_from_slice(&19u32.to_le_bytes());
        ps2_iso[de + 10..de + 14].copy_from_slice(&(cnf_bytes.len() as u32).to_le_bytes());
        ps2_iso[de + 32] = name.len() as u8;
        ps2_iso[de + 33..de + 33 + name.len()].copy_from_slice(name);
        ps2_iso[19 * 2048..19 * 2048 + cnf_bytes.len()].copy_from_slice(cnf_bytes);
        let (ps2_game, _) = import(root, "Bio4.iso", &ps2_iso[..], || false).unwrap();
        assert_eq!(ps2_game.platform, "ps2");

        // 5. PS2, PSV, and Wii U BIOS/firmware matching
        assert!(is_known_bios_filename("SCPH-70004.BIN"));
        assert!(is_known_bios_filename("bios.mec"));
        assert!(is_known_bios_filename("firmware.pup"));
        assert!(is_known_bios_filename("keys.txt"));
        assert_eq!(
            import_bios_file(root, "SCPH-70004.BIN", &[0x12u8; 1024][..]).unwrap(),
            Some("pcsx2/bios/SCPH-70004.BIN".to_owned())
        );
        assert_eq!(
            import_bios_file(root, "keys.txt", &b"0005000010143400 # key\n"[..]).unwrap(),
            Some("Cemu/keys.txt".to_owned())
        );
        assert_eq!(
            import_bios_file(root, "PSP2UPDAT.PUP", &[0x34u8; 2048][..]).unwrap(),
            Some("vita3k/PSP2UPDAT.PUP".to_owned())
        );
        assert_eq!(
            import_bios_file(root, "preinst.pup", &[0x56u8; 2048][..]).unwrap(),
            Some("vita3k/preinst.pup".to_owned())
        );
        assert_eq!(
            import_bios_in_dir(root, "bios/pcsx2/bios", "japan_v220.bin", &[0x78u8; 1024][..])
                .unwrap(),
            Some("pcsx2/bios/japan_v220.bin".to_owned())
        );
        let rows = inspect_android_bios_i18n(root, true);
        assert!(rows.iter().any(|r| r.platform == "ps2" && r.ready));
        assert!(rows.iter().any(|r| r.platform == "psv" && r.name == "vita3k/firmware.pup" && r.ready));
        assert!(rows.iter().any(|r| r.platform == "wiiu" && r.ready));

        // Cover removal keeps ROMs intact; clean_library drops malformed dirs; remove_all_games clears library.
        set_cover_rgba(root, "flash", &f_game.hash, &[120u8; 16], 2, 2).unwrap();
        assert!(cover(root, "flash", &f_game.hash).is_some());
        assert!(remove_all_covers(root).unwrap() >= 1);
        assert!(cover(root, "flash", &f_game.hash).is_none());
        assert!(!scan(root).unwrap().is_empty());

        let broken = root.join("nes").join("broken-entry");
        fs::create_dir_all(&broken).unwrap();
        assert_eq!(clean_library(root).unwrap(), 1);
        assert!(!broken.exists());

        assert!(remove_all_games(root).unwrap() >= 2);
        assert!(scan(root).unwrap().is_empty());

        let prefs = MobilePrefs {
            perf_enabled: false,
            reduce_motion: true,
            ..MobilePrefs::default()
        };
        save_prefs(root, prefs).unwrap();
        let loaded = load_prefs(root);
        assert!(!loaded.perf_enabled);
        assert!(loaded.reduce_motion);
        assert!(MobilePrefs::default().perf_enabled);
    }
}
