//! 应用非机密偏好设置（`<root>/app-prefs-v1.json` 原子读写）与密钥库衔接。
//!
//! 机密凭据（WebDAV 密码、端到端加密口令、元数据 Bearer Token）一律存放在
//! 系统钥匙串 / `CredentialStore`，永不写入 JSON 文件。

use retrobox_domain::credentials::CredentialStore;
use retrobox_sync::pairing;
use retrobox_sync::sync::{LocalFolderProvider, SyncProvider, WebDavProvider};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
mod account;
pub(crate) use account::{account_inputs, save_account};
static PREFS_DISK: std::sync::Mutex<()> = std::sync::Mutex::new(());
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const SECRET_WEBDAV_PASSWORD: &str = "webdav-password";
pub(crate) const SECRET_SYNC_PASSPHRASE: &str = "sync-passphrase";
pub(crate) const SECRET_METADATA_TOKEN: &str = "token";

fn default_true() -> bool {
    true
}
fn default_volume() -> u32 {
    100
}
fn default_cover_mode() -> String {
    "auto".into()
}
fn default_sync_mode() -> String {
    "local".into()
}
fn default_prompt_style() -> String {
    "auto".into()
}
pub(crate) fn default_perf_position() -> String {
    "top-right".into()
}
pub(crate) fn normalize_perf_position(raw: &str) -> &'static str {
    match raw {
        "top-left" => "top-left",
        "bottom-left" => "bottom-left",
        "bottom-right" => "bottom-right",
        _ => "top-right",
    }
}
fn default_deadzone() -> u32 {
    35
}
fn default_touch_opacity() -> u32 {
    75
}
fn default_update_channel() -> String {
    if crate::updater::CURRENT_APP_VERSION.contains('-') {
        "beta".into()
    } else {
        "stable".into()
    }
}
pub(crate) fn normalize_update_channel(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("beta") {
        "beta"
    } else {
        "stable"
    }
}
fn default_port_assignments() -> [String; 4] {
    [
        "auto".into(),
        "auto".into(),
        "auto".into(),
        "auto".into(),
    ]
}
fn default_ui_pad_scope() -> String {
    "any".into()
}
fn default_keyboard_port() -> Option<u8> {
    Some(0)
}

/// 单个作用域（`"ui"` 或核心 ID）的独立输入配置：不与“全局默认”混用或继承。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ScopedInputConfig {
    pub(crate) keys: BTreeMap<String, String>,
    pub(crate) gamepad_buttons: BTreeMap<String, String>,
    /// 各玩家槽位 (P1..P4) 选定的 Libretro 控制器设备子类 ID（来自 `SET_CONTROLLER_INFO`）。
    pub(crate) port_devices: [Option<u32>; 4],
    /// 核心专属震动倍率（`0..=100`，`None` 跟随应用级开关/100%）。
    pub(crate) rumble_gain: Option<u32>,
    /// 体感模拟方式（`"auto"` / `"mouse"` / `"right_stick"` / `"keys"` / `"off"`）。
    pub(crate) motion_mode: Option<String>,
    /// 体感灵敏度（`20..=300`%）。
    pub(crate) motion_sensitivity: Option<u32>,
    /// 键盘直通模式（Flash / Java 等关闭界面单键热键拦截）。
    pub(crate) keyboard_passthrough: Option<bool>,
}

impl Default for ScopedInputConfig {
    fn default() -> Self {
        Self {
            keys: BTreeMap::new(),
            gamepad_buttons: BTreeMap::new(),
            port_devices: [None; 4],
            rumble_gain: None,
            motion_mode: None,
            motion_sensitivity: None,
            keyboard_passthrough: None,
        }
    }
}

impl ScopedInputConfig {
    pub(crate) fn is_default_clean(&self) -> bool {
        self.keys.is_empty()
            && self.gamepad_buttons.is_empty()
            && self.port_devices.iter().all(Option::is_none)
            && self.rumble_gain.is_none()
            && self.motion_mode.is_none()
            && self.motion_sensitivity.is_none()
            && self.keyboard_passthrough.is_none()
    }
}

/// 单个 Wii U 游戏的汉化包 / Mod 持久化偏好（按基础 Title ID 或游戏 ID 索引）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WiiuGameModPrefs {
    /// 已启用的 Mod ID 列表（顺序即覆盖优先级，索引越大 `fsPriority` 越高）。
    /// `None` 表示首次尚未配置（若仅发现 1 个汉化包则默认开启）；`Some(vec![])` 表示用户显式全部关闭。
    pub(crate) enabled: Option<Vec<String>>,
    /// 用户手动关联的外部 Mod 目录或 `.zip` 文件路径。
    pub(crate) extra_paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AppPrefs {
    pub(crate) language_en: bool,
    pub(crate) perf_monitor: bool,
    #[serde(default = "default_perf_position")]
    pub(crate) perf_position: String,
    pub(crate) reduce_motion: bool,
    #[serde(default = "default_volume")]
    pub(crate) volume: u32,
    pub(crate) muted: bool,
    pub(crate) rom_folders: Vec<PathBuf>,
    #[serde(default = "default_cover_mode")]
    pub(crate) cover_mode: String,
    pub(crate) metadata_url: String,
    #[serde(default = "default_sync_mode")]
    pub(crate) sync_mode: String,
    pub(crate) local_sync_dir: Option<PathBuf>,
    pub(crate) webdav_url: String,
    pub(crate) webdav_user: String,
    pub(crate) webdav_generation: Option<String>,
    pub(crate) bios_filter_mode: i32,
    #[serde(default = "default_prompt_style")]
    pub(crate) key_prompt_style: String,
    #[serde(default = "default_deadzone")]
    pub(crate) analog_deadzone: u32,
    #[serde(default = "default_true")]
    pub(crate) rumble_enabled: bool,
    pub(crate) touch_controls: bool,
    #[serde(default = "default_touch_opacity")]
    pub(crate) touch_opacity: u32,
    #[serde(default = "default_update_channel")]
    pub(crate) update_channel: String,
    #[serde(default)]
    pub(crate) update_mirror_url: String,
    #[serde(default = "default_true")]
    pub(crate) auto_check_updates: bool,
    #[serde(default)]
    pub(crate) skipped_update_version: String,
    /// 输入架构版本号：v2 起采用 `"ui"` + 28 核心全独立最佳默认配置，不再使用全局继承。
    #[serde(default)]
    pub(crate) input_schema_version: u32,
    #[serde(default)]
    pub(crate) scoped_inputs: BTreeMap<String, ScopedInputConfig>,
    #[serde(default = "default_port_assignments")]
    pub(crate) port_pad_assignments: [String; 4],
    /// 桌面键盘分配到的玩家端口（`0..=3` 或 `None` 禁用）。
    #[serde(default = "default_keyboard_port")]
    pub(crate) keyboard_port: Option<u8>,
    /// 界面手柄控制权（`"any"` 任意已连接手柄 | `"p1"` 仅限 P1）。
    #[serde(default = "default_ui_pad_scope")]
    pub(crate) ui_pad_scope: String,
    /// 按 Wii U 游戏（基础 Title ID / 游戏 ID）保存的汉化包与 Mod 按需开关与外部路径。
    #[serde(default)]
    pub(crate) wiiu_game_mods: BTreeMap<String, WiiuGameModPrefs>,
    // 旧版字段仅作反序列化兼容保留（加载 v1 时按约定统一重置为新独立方案）
    #[serde(default, skip_serializing)]
    pub(crate) custom_keys: BTreeMap<String, String>,
    #[serde(default, skip_serializing)]
    pub(crate) platform_custom_keys: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing)]
    pub(crate) custom_gamepad_buttons: BTreeMap<String, String>,
    #[serde(default, skip_serializing)]
    pub(crate) platform_custom_gamepad_buttons: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            language_en: false,
            perf_monitor: false,
            perf_position: default_perf_position(),
            reduce_motion: false,
            volume: default_volume(),
            muted: false,
            rom_folders: Vec::new(),
            cover_mode: default_cover_mode(),
            metadata_url: String::new(),
            sync_mode: default_sync_mode(),
            local_sync_dir: None,
            webdav_url: String::new(),
            webdav_user: String::new(),
            webdav_generation: None,
            bios_filter_mode: 0,
            key_prompt_style: default_prompt_style(),
            analog_deadzone: default_deadzone(),
            rumble_enabled: true,
            touch_controls: false,
            touch_opacity: default_touch_opacity(),
            update_channel: default_update_channel(),
            update_mirror_url: String::new(),
            auto_check_updates: true,
            skipped_update_version: String::new(),
            input_schema_version: 3,
            scoped_inputs: BTreeMap::new(),
            port_pad_assignments: default_port_assignments(),
            keyboard_port: default_keyboard_port(),
            ui_pad_scope: default_ui_pad_scope(),
            wiiu_game_mods: BTreeMap::new(),
            custom_keys: BTreeMap::new(),
            platform_custom_keys: BTreeMap::new(),
            custom_gamepad_buttons: BTreeMap::new(),
            platform_custom_gamepad_buttons: BTreeMap::new(),
        }
    }
}

impl AppPrefs {
    pub(crate) fn path(root: &Path) -> PathBuf {
        root.join("app-prefs-v1.json")
    }

    pub(crate) fn load(root: &Path) -> Self {
        let path = Self::path(root);
        let mut prefs: Self = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if !path.exists() {
            if let Ok(raw) = fs::read_to_string(root.join("perf-monitor.txt")) {
                prefs.perf_monitor = raw.trim() == "1";
            }
        }
        prefs.volume = prefs.volume.min(100);
        prefs.analog_deadzone = prefs.analog_deadzone.clamp(5, 80);
        prefs.touch_opacity = prefs.touch_opacity.clamp(20, 100);
        if !matches!(prefs.cover_mode.as_str(), "auto" | "custom" | "off") {
            prefs.cover_mode = default_cover_mode();
        }
        if !matches!(prefs.sync_mode.as_str(), "local" | "webdav") {
            prefs.sync_mode = default_sync_mode();
        }
        if !matches!(
            prefs.key_prompt_style.as_str(),
            "auto" | "xbox" | "ps" | "switch" | "keyboard"
        ) {
            prefs.key_prompt_style = default_prompt_style();
        }
        prefs.perf_position = normalize_perf_position(&prefs.perf_position).to_owned();
        prefs.update_channel = normalize_update_channel(&prefs.update_channel).to_owned();
        if prefs.input_schema_version < 2 {
            // 决策 2B：升级自旧版全局继承方案时，干净初始化为“UI + 各核心最佳默认”。
            prefs.input_schema_version = 3;
            prefs.scoped_inputs.clear();
            prefs.custom_keys.clear();
            prefs.platform_custom_keys.clear();
            prefs.custom_gamepad_buttons.clear();
            prefs.platform_custom_gamepad_buttons.clear();
            prefs.keyboard_port = Some(0);
        } else if prefs.input_schema_version == 2 {
            // 修复 v2 早期缺失 default_keyboard_port 导致的升级误置为 None（禁用桌面键盘）问题。
            prefs.input_schema_version = 3;
            if prefs.keyboard_port.is_none() {
                prefs.keyboard_port = Some(0);
            }
        }
        if !matches!(prefs.ui_pad_scope.as_str(), "any" | "p1") {
            prefs.ui_pad_scope = default_ui_pad_scope();
        }
        if let Some(kp) = prefs.keyboard_port {
            if kp >= 4 {
                prefs.keyboard_port = Some(0);
            }
        }
        for slot in &mut prefs.port_pad_assignments {
            if slot.trim().is_empty() {
                *slot = "auto".into();
            }
        }
        prefs
    }

    pub(crate) fn scoped_keys_map(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        self.scoped_inputs
            .iter()
            .filter(|(_, cfg)| !cfg.keys.is_empty())
            .map(|(k, cfg)| (k.clone(), cfg.keys.clone()))
            .collect()
    }

    pub(crate) fn scoped_pads_map(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        self.scoped_inputs
            .iter()
            .filter(|(_, cfg)| !cfg.gamepad_buttons.is_empty())
            .map(|(k, cfg)| (k.clone(), cfg.gamepad_buttons.clone()))
            .collect()
    }

    pub(crate) fn save_atomic(&self, root: &Path) -> Result<(), String> {
        let _disk = PREFS_DISK.lock().map_err(|_| "prefs lock")?;
        // A queued slider snapshot must never roll back a later credential commit.
        let mut latest = self.clone();
        if let Ok(json) = fs::read(Self::path(root)) {
            if let Ok(current) = serde_json::from_slice::<Self>(&json) {
                if current.webdav_generation != self.webdav_generation {
                    latest.copy_account(&current);
                }
            }
        }
        latest.write_snapshot(root)
    }

    fn copy_account(&mut self, source: &Self) {
        self.sync_mode.clone_from(&source.sync_mode);
        self.webdav_url.clone_from(&source.webdav_url);
        self.webdav_user.clone_from(&source.webdav_user);
        self.webdav_generation.clone_from(&source.webdav_generation);
    }

    fn write_snapshot(&self, root: &Path) -> Result<(), String> {
        fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let mut tmp = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut tmp, self).map_err(|e| e.to_string())?;
        tmp.as_file().sync_all().map_err(|e| e.to_string())?;
        tmp.persist(Self::path(root))
            .map_err(|e| e.error.to_string())?;
        Ok(())
    }

    /// 合并并发滑块/开关写入：通过单后台写入线程按序取出最新快照原子落盘，避免同名临时文件竞争与乱序覆盖。
    pub(crate) fn save_async(&self, root: PathBuf) {
        use std::sync::{Arc, Condvar, Mutex, OnceLock};
        struct PrefsWriter {
            pending: Mutex<Option<(PathBuf, AppPrefs)>>,
            cv: Condvar,
        }
        static WRITER: OnceLock<Arc<PrefsWriter>> = OnceLock::new();
        let writer = WRITER.get_or_init(|| {
            let w = Arc::new(PrefsWriter {
                pending: Mutex::new(None),
                cv: Condvar::new(),
            });
            let bg = Arc::clone(&w);
            let _ = std::thread::Builder::new()
                .name("retrobox-prefs-writer".into())
                .spawn(move || {
                    let mut guard = bg.pending.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        while guard.is_none() {
                            guard = bg.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        if let Some((path, prefs)) = guard.take() {
                            drop(guard);
                            let _ = prefs.save_atomic(&path);
                            guard = bg.pending.lock().unwrap_or_else(|e| e.into_inner());
                        }
                    }
                });
            w
        });
        *writer.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some((root, self.clone()));
        writer.cv.notify_one();
    }

    pub(crate) fn add_rom_folder_normalized(&mut self, normalized: PathBuf) {
        if !self.rom_folders.iter().any(|p| p == &normalized) {
            self.rom_folders.push(normalized);
        }
    }

    #[cfg(test)]
    pub(crate) fn add_rom_folder(&mut self, folder: PathBuf) {
        let normalized = canonicalize_clean(&folder);
        if !self
            .rom_folders
            .iter()
            .any(|p| p == &normalized || canonicalize_clean(p) == normalized)
        {
            self.rom_folders.push(normalized);
        }
    }

    pub(crate) fn remove_rom_folder(&mut self, folder: &Path) {
        if self.rom_folders.iter().any(|p| p == folder) {
            self.rom_folders.retain(|p| p != folder);
            return;
        }
        let normalized = canonicalize_clean(folder);
        self.rom_folders
            .retain(|p| canonicalize_clean(p) != normalized && p != folder);
    }
}

pub(crate) fn canonicalize_clean(path: &Path) -> PathBuf {
    let raw = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    retrobox_domain::platform::strip_windows_verbatim_prefix(&raw)
}

#[derive(Clone, Debug)]
pub(crate) struct WebDavParams {
    pub(crate) local_root: PathBuf,
    pub(crate) url: String,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) passphrase: String,
    pub(crate) uses_pairing_key: bool,
}

/// 解析 WebDAV 同步连接参数与主加密口令（环境覆盖或应用设置 + 系统钥匙串）。
pub(crate) fn resolve_webdav_params(
    default_root: &Path,
    prefs: &AppPrefs,
    store: &dyn CredentialStore,
) -> Result<Option<WebDavParams>, &'static str> {
    let local_root = prefs
        .local_sync_dir
        .as_deref()
        .unwrap_or(default_root)
        .to_path_buf();
    if let Ok(url) = env::var("RETROBOX_WEBDAV_URL") {
        let (passphrase, uses_pairing_key) = match env::var("RETROBOX_SYNC_PASSWORD") {
            Ok(v) => (v, false),
            Err(_) => (
                store
                    .get(pairing::KEY)
                    .map_err(|_| "storage")?
                    .ok_or("key")?,
                true,
            ),
        };
        return Ok(Some(WebDavParams {
            local_root,
            url,
            username: env::var("RETROBOX_WEBDAV_USER").unwrap_or_default(),
            password: env::var("RETROBOX_WEBDAV_PASSWORD").unwrap_or_default(),
            passphrase,
            uses_pairing_key,
        }));
    }

    if prefs.sync_mode == "webdav" {
        if prefs.webdav_url.trim().is_empty() {
            return Err("config");
        }
        // A launch or bulk sync may have queued a snapshot before a switch.
        if AppPrefs::load(default_root).webdav_generation != prefs.webdav_generation {
            return Err("changed");
        }
        let (saved_password, saved_key) =
            account::read_secrets(prefs, store).map_err(|_| "storage")?;
        let password = env::var("RETROBOX_WEBDAV_PASSWORD").unwrap_or(saved_password);
        let manual = env::var("RETROBOX_SYNC_PASSWORD")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or(saved_key);
        let (passphrase, uses_pairing_key) = match manual {
            Some(v) => (v, false),
            None => (
                store.get(pairing::KEY).map_err(|_| "storage")?.ok_or("key")?,
                true,
            ),
        };
        return Ok(Some(WebDavParams {
            local_root,
            url: prefs.webdav_url.trim().to_owned(),
            username: prefs.webdav_user.trim().to_owned(),
            password,
            passphrase,
            uses_pairing_key,
        }));
    }

    Ok(None)
}

// 启动前检查在核心线程执行，同步及迁移在串行同步线程执行。
pub(crate) fn cloud_gate() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GATE.try_lock().map_err(|_| "云同步繁忙，请稍后重试".to_string())
}

/// 根据环境覆盖、应用偏好与密钥库构造同步后端。
pub(crate) fn build_sync_provider(
    default_root: &Path,
    prefs: &AppPrefs,
    store: &dyn CredentialStore,
) -> Result<Box<dyn SyncProvider + Send + Sync>, &'static str> {
    if let Some(params) = resolve_webdav_params(default_root, prefs, store)? {
        if retrobox_sync::sync::rotation_pending(store).map_err(|_| "storage")? {
            return Err("changed");
        }
        return Ok(Box::new(
            WebDavProvider::new(
                params.local_root,
                params.url,
                params.username,
                params.password,
                params.passphrase,
            )
            .map_err(|_| "config")?
            .with_nes_battery(default_root.join("sram")),
        ));
    }

    let local_root = prefs
        .local_sync_dir
        .as_deref()
        .unwrap_or(default_root)
        .to_path_buf();
    Ok(Box::new(
        LocalFolderProvider::new(local_root)
            .map_err(|_| "failed")?
            .with_nes_battery(default_root.join("sram")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemStore(Mutex<HashMap<String, String>>);

    impl CredentialStore for MemStore {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(key.to_owned(), value.to_owned());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn roundtrip_atomic_save_and_load_preserves_fields_without_secrets() {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-prefs-test-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let mut prefs = AppPrefs {
            language_en: true,
            perf_position: "bottom-left".into(),
            reduce_motion: true,
            volume: 80,
            muted: true,
            cover_mode: "custom".into(),
            metadata_url: "https://meta.example.com".into(),
            sync_mode: "webdav".into(),
            webdav_url: "https://dav.example.com".into(),
            webdav_user: "alice".into(),
            key_prompt_style: "ps".into(),
            analog_deadzone: 25,
            touch_controls: true,
            touch_opacity: 60,
            update_channel: "beta".into(),
            update_mirror_url: "https://mirror.example.com/release-v1.json".into(),
            auto_check_updates: false,
            skipped_update_version: "0.2.5".into(),
            ..Default::default()
        };
        prefs.scoped_inputs.entry("ui".into()).or_default().keys.insert("a".into(), "k".into());
        let arcade = prefs.scoped_inputs.entry("arcade".into()).or_default();
        arcade.keys.insert("a".into(), "space".into());
        arcade.gamepad_buttons.insert("a".into(), "east".into());
        arcade.rumble_gain = Some(80);
        let ps1 = prefs.scoped_inputs.entry("ps1".into()).or_default();
        ps1.gamepad_buttons.insert("a".into(), "south".into());
        ps1.port_devices[0] = Some(517);
        prefs.port_pad_assignments = ["auto".into(), "none".into(), "auto".into(), "auto".into()];
        prefs.keyboard_port = Some(1);
        prefs.ui_pad_scope = "p1".into();
        prefs.save_atomic(&dir).unwrap();

        let raw = fs::read_to_string(AppPrefs::path(&dir)).unwrap();
        assert!(!raw.contains("webdav_password"));
        assert!(!raw.contains("sync_passphrase"));
        assert!(!raw.contains("metadata_token"));

        let loaded = AppPrefs::load(&dir);
        assert_eq!(loaded, prefs);

        // 旧版 v1 JSON（含 custom_keys / platform_custom_keys 且无 input_schema_version / keyboard_port）
        // 加载时清空旧全局方案并初始化为全独立方案，同时桌面键盘默认归属 P1（Some(0)）。
        let legacy_path = AppPrefs::path(&dir);
        fs::write(
            &legacy_path,
            r#"{"custom_keys":{"a":"z"},"platform_custom_keys":{"arcade":{"a":"space"}}}"#,
        )
        .unwrap();
        let migrated = AppPrefs::load(&dir);
        assert_eq!(migrated.input_schema_version, 3);
        assert!(migrated.scoped_inputs.is_empty());
        assert_eq!(migrated.keyboard_port, Some(0));

        // 早期 v2 JSON 因缺省反序列化误写入 keyboard_port: null，升级到 v3 时恢复 P1 且保留自定义键位。
        fs::write(
            &legacy_path,
            r#"{"input_schema_version":2,"keyboard_port":null,"scoped_inputs":{"nes":{"keys":{"a":"k"}}}}"#,
        )
        .unwrap();
        let recovered = AppPrefs::load(&dir);
        assert_eq!(recovered.input_schema_version, 3);
        assert_eq!(recovered.keyboard_port, Some(0));
        assert_eq!(
            recovered
                .scoped_inputs
                .get("nes")
                .and_then(|c| c.keys.get("a"))
                .map(String::as_str),
            Some("k")
        );

        // v3 中用户主动禁用桌面键盘（keyboard_port: null）应被保留。
        fs::write(
            &legacy_path,
            r#"{"input_schema_version":3,"keyboard_port":null}"#,
        )
        .unwrap();
        let intentionally_disabled = AppPrefs::load(&dir);
        assert_eq!(intentionally_disabled.input_schema_version, 3);
        assert_eq!(intentionally_disabled.keyboard_port, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_and_remove_rom_folder_deduplicates_paths() {
        let mut prefs = AppPrefs::default();
        let a = std::env::temp_dir();
        prefs.add_rom_folder(a.clone());
        prefs.add_rom_folder(a.clone());
        assert_eq!(prefs.rom_folders.len(), 1);
        prefs.remove_rom_folder(&a);
        assert!(prefs.rom_folders.is_empty());
    }

    #[test]
    fn build_sync_provider_selects_local_or_requires_key_for_webdav() {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-prefs-sync-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let store = MemStore::default();
        let mut prefs = AppPrefs::default();
        assert!(build_sync_provider(&dir, &prefs, &store).is_ok());

        prefs.sync_mode = "webdav".into();
        prefs.webdav_url = "https://dav.example.com".into();
        assert_eq!(build_sync_provider(&dir, &prefs, &store).err(), Some("key"));

        store.set(SECRET_SYNC_PASSPHRASE, "my-strong-secret").unwrap();
        assert!(build_sync_provider(&dir, &prefs, &store).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_manual_secret_must_not_fall_back_to_pairing_key() {
        struct Locked;
        impl CredentialStore for Locked {
            fn get(&self, key: &str) -> Result<Option<String>, String> {
                match key {
                    SECRET_SYNC_PASSPHRASE => Err("locked".into()),
                    pairing::KEY => Ok(Some("existing".into())),
                    _ => Ok(None),
                }
            }
            fn set(&self, _: &str, _: &str) -> Result<(), String> { unreachable!() }
            fn delete(&self, _: &str) -> Result<(), String> { unreachable!() }
        }
        let prefs = AppPrefs {
            sync_mode: "webdav".into(),
            webdav_url: "https://dav.example.com".into(),
            ..Default::default()
        };
        assert_eq!(resolve_webdav_params(Path::new("."), &prefs, &Locked).err(), Some("storage"));
    }

    #[test]
    fn concurrent_save_async_preserves_valid_latest_json() {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-prefs-async-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        for v in 1..=50 {
            let prefs = AppPrefs {
                volume: v,
                ..Default::default()
            };
            prefs.save_async(dir.clone());
        }
        let target = AppPrefs::path(&dir);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut loaded = None;
        while std::time::Instant::now() < deadline {
            if let Ok(raw) = fs::read_to_string(&target) {
                if let Ok(parsed) = serde_json::from_str::<AppPrefs>(&raw) {
                    if parsed.volume == 50 {
                        loaded = Some(parsed);
                        break;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(loaded.map(|p| p.volume), Some(50));
        let _ = fs::remove_dir_all(&dir);
    }
}
