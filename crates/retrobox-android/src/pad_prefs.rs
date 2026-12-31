//! 虚拟手柄用户自定义布局持久化（按 `(template_id, orientation)` 保存至 `pad-layouts-v1.json`）。

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::Path,
};

const PAD_LAYOUTS_FILE: &str = "pad-layouts-v1.json";
pub const GROUP_COUNT: usize = 6;

fn default_one() -> f32 {
    1.0
}

/// 单个控件分组（左手主控 / 右手主控 / 左肩键 / 右肩键 / 居中系统键 / 辅助摇杆或快捷键条）的相对偏移与样式。
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GroupTransform {
    /// 相对画布宽度的横向归一化偏移（`[-0.35, 0.35]`）
    pub dx_norm: f32,
    /// 相对画布高度的纵向归一化偏移（`[-0.35, 0.35]`）
    pub dy_norm: f32,
    /// 分组整体缩放系数（`0.70..=1.45`）
    #[serde(default = "default_one")]
    pub scale: f32,
    /// 分组相对全局透明度的倍率（`0.25..=1.0`）
    #[serde(default = "default_one")]
    pub opacity: f32,
    /// 是否在游戏画面上隐藏此分组
    pub hidden: bool,
}

impl Default for GroupTransform {
    fn default() -> Self {
        Self {
            dx_norm: 0.0,
            dy_norm: 0.0,
            scale: 1.0,
            opacity: 1.0,
            hidden: false,
        }
    }
}

impl GroupTransform {
    pub fn normalized(mut self) -> Self {
        if !self.dx_norm.is_finite() {
            self.dx_norm = 0.0;
        }
        if !self.dy_norm.is_finite() {
            self.dy_norm = 0.0;
        }
        if !self.scale.is_finite() {
            self.scale = 1.0;
        }
        if !self.opacity.is_finite() {
            self.opacity = 1.0;
        }
        self.dx_norm = self.dx_norm.clamp(-0.35, 0.35);
        self.dy_norm = self.dy_norm.clamp(-0.35, 0.35);
        self.scale = self.scale.clamp(0.70, 1.45);
        self.opacity = self.opacity.clamp(0.25, 1.0);
        self
    }

    pub fn is_identity(&self) -> bool {
        !self.hidden
            && self.dx_norm.abs() < 0.002
            && self.dy_norm.abs() < 0.002
            && (self.scale - 1.0).abs() < 0.01
            && (self.opacity - 1.0).abs() < 0.01
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CustomPadLayout {
    pub groups: [GroupTransform; GROUP_COUNT],
}

impl CustomPadLayout {
    pub fn normalized(mut self) -> Self {
        for g in &mut self.groups {
            *g = g.normalized();
        }
        self
    }

    pub fn is_identity(&self) -> bool {
        self.groups.iter().all(GroupTransform::is_identity)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadLayoutStore {
    pub version: u32,
    pub entries: BTreeMap<String, CustomPadLayout>,
}

impl Default for PadLayoutStore {
    fn default() -> Self {
        Self {
            version: 1,
            entries: BTreeMap::new(),
        }
    }
}

impl PadLayoutStore {
    pub fn layout_key(template_key: &str, landscape: bool) -> String {
        format!(
            "{template_key}:{}",
            if landscape { "land" } else { "port" }
        )
    }

    pub fn get(&self, template_key: &str, landscape: bool) -> CustomPadLayout {
        let key = Self::layout_key(template_key, landscape);
        self.entries
            .get(&key)
            .copied()
            .map(CustomPadLayout::normalized)
            .unwrap_or_default()
    }

    pub fn set(&mut self, template_key: &str, landscape: bool, layout: CustomPadLayout) {
        let key = Self::layout_key(template_key, landscape);
        let norm = layout.normalized();
        if norm.is_identity() {
            self.entries.remove(&key);
        } else {
            self.entries.insert(key, norm);
        }
    }

    pub fn reset(&mut self, template_key: &str, landscape: bool) -> bool {
        let key = Self::layout_key(template_key, landscape);
        self.entries.remove(&key).is_some()
    }
}

pub fn load_store(root: &Path) -> PadLayoutStore {
    let path = root.join(PAD_LAYOUTS_FILE);
    let Ok(bytes) = fs::read(path) else {
        return PadLayoutStore::default();
    };
    let mut store = serde_json::from_slice::<PadLayoutStore>(&bytes).unwrap_or_default();
    store.version = 1;
    store.entries.retain(|_, v| {
        *v = v.normalized();
        !v.is_identity()
    });
    store
}

pub fn save_store(root: &Path, store: &PadLayoutStore) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let path = root.join(PAD_LAYOUTS_FILE);
    let tmp = tempfile::NamedTempFile::new_in(root)?;
    let mut file = tmp.as_file();
    let payload = serde_json::to_vec_pretty(store)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    file.write_all(&payload)?;
    file.sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_layout_store_clamps_dedups_and_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        let mut store = load_store(root);
        assert!(store.entries.is_empty());

        let mut custom = CustomPadLayout::default();
        custom.groups[0] = GroupTransform {
            dx_norm: 0.99,
            dy_norm: -0.99,
            scale: 2.5,
            opacity: 0.05,
            hidden: false,
        };
        custom.groups[2] = GroupTransform {
            hidden: true,
            ..Default::default()
        };
        store.set("gamecube", true, custom);
        // 竖屏配置与横屏互相独立
        assert!(store.get("gamecube", false).is_identity());

        save_store(root, &store).unwrap();
        let loaded = load_store(root);
        let got = loaded.get("gamecube", true);
        assert!((got.groups[0].dx_norm - 0.35).abs() < 1e-5);
        assert!((got.groups[0].dy_norm + 0.35).abs() < 1e-5);
        assert!((got.groups[0].scale - 1.45).abs() < 1e-5);
        assert!((got.groups[0].opacity - 0.25).abs() < 1e-5);
        assert!(got.groups[2].hidden);

        assert!(store.reset("gamecube", true));
        assert!(store.get("gamecube", true).is_identity());
        save_store(root, &store).unwrap();
        assert!(load_store(root).entries.is_empty());
    }
}
