//! 存档工件领域模型与槽位语义：即时存档/自动存档共用的数据结构与完整性
//! 计算。存档管理器（槽位策略、电池存档、迁移）后续在 `retrobox-save`
//! crate 实现，同步引擎与模拟器运行时共享本模块类型。

use sha2::{Digest, Sha256};
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// 自动存档槽位号（手动槽位为 0-9）
pub const AUTO_SLOT: u32 = 99;

/// 原生目录存档快照槽位号（供 PSV `ux0/user/00/savedata/<tid>` 与 Wii U `mlc01/usr/save/<tid>` 复用同步管线）
pub const NATIVE_SAVE_SLOT: u32 = 100;

/// Only savestates can be tried across builds of the same libretro library.
/// This is a preflight check. The core still has to accept the serialized bytes.
pub fn matches_save_core(slot: u32, saved: &str, current: &str) -> bool {
    if saved == current {
        return true;
    }
    if !matches!(slot, 0..=9 | AUTO_SLOT) {
        return false;
    }
    fn library(identity: &str) -> Option<&str> {
        let (name, build) = identity.split_once('@')?;
        (!name.trim().is_empty() && !build.trim().is_empty() && !build.contains('@'))
            .then_some(name)
    }
    matches!((library(saved), library(current)), (Some(a), Some(b)) if a == b)
}

/// 解码常见 XML 字符实体并折叠空白。
pub fn decode_xml_entities(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 按候选标签顺序解析简单 XML 文本内容（供 Wii U `meta.xml` 读取标题与 `<title_id>`）。
pub fn parse_meta_xml_tag(xml: &str, tags: &[&str]) -> Option<String> {
    for tag in tags {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        if let Some(start) = xml.find(&open) {
            if let Some(gt) = xml[start..].find('>') {
                let body_start = start + gt + 1;
                if let Some(end) = xml[body_start..].find(&close) {
                    let cleaned = decode_xml_entities(&xml[body_start..body_start + end]);
                    if !cleaned.is_empty() {
                        return Some(cleaned);
                    }
                }
            }
        }
    }
    None
}

/// 从 Sony `\0PSF` (`param.sfo`) 二进制按候选键优先级读取字符串字段（例如 `["TITLE", "STITLE"]` 或 `["TITLE_ID"]`）。
pub fn parse_param_sfo_field(bytes: &[u8], keys: &[&str]) -> Option<String> {
    if bytes.len() < 20 || &bytes[0..4] != b"\0PSF" {
        return None;
    }
    let key_table_start = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let data_table_start = u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize;
    let entry_count = (u32::from_le_bytes(bytes[16..20].try_into().ok()?) as usize).min(256);

    let mut values: Vec<(usize, String)> = Vec::new();
    for i in 0..entry_count {
        let base = 20 + i * 16;
        if base + 16 > bytes.len() {
            break;
        }
        let key_offset = u16::from_le_bytes(bytes[base..base + 2].try_into().ok()?) as usize;
        let data_len = u32::from_le_bytes(bytes[base + 4..base + 8].try_into().ok()?) as usize;
        let data_offset = u32::from_le_bytes(bytes[base + 12..base + 16].try_into().ok()?) as usize;
        let key_pos = key_table_start.checked_add(key_offset)?;
        if key_pos >= bytes.len() {
            continue;
        }
        let key_end = bytes[key_pos..]
            .iter()
            .position(|&b| b == 0)
            .map_or(bytes.len(), |rel| key_pos + rel);
        let key = std::str::from_utf8(&bytes[key_pos..key_end]).unwrap_or_default();
        let Some(priority) = keys.iter().position(|&k| k == key) else {
            continue;
        };
        let val_start = data_table_start.checked_add(data_offset)?;
        let val_end = val_start.checked_add(data_len)?.min(bytes.len());
        if val_start >= val_end {
            continue;
        }
        let raw = &bytes[val_start..val_end];
        let trimmed_bytes = raw.split(|&b| b == 0).next().unwrap_or(raw);
        let cleaned = String::from_utf8_lossy(trimmed_bytes)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if cleaned.is_empty() {
            continue;
        }
        if priority == 0 {
            return Some(cleaned);
        }
        values.push((priority, cleaned));
    }
    values.sort_by_key(|(prio, _)| *prio);
    values.into_iter().next().map(|(_, val)| val)
}

/// 规范化 PS Vita 9 位字母数字标题编号（如 `PCSA00017`）。
pub fn normalize_psv_title_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 9 && trimmed.bytes().all(|b| b.is_ascii_alphanumeric()) {
        let up = trimmed.to_ascii_uppercase();
        if up[..4].bytes().all(|b| b.is_ascii_alphabetic())
            && up[4..].bytes().all(|b| b.is_ascii_digit())
        {
            return Some(up);
        }
    }
    None
}

/// 规范化 Wii U 16 位十六进制标题编号（如 `00050000101c9400`），兼容去除 `_v0`/`-`/` `。
pub fn normalize_wiiu_title_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .split(['_', ' '])
        .next()
        .unwrap_or(trimmed)
        .replace('-', "");
    if stripped.len() == 16 && stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(stripped.to_ascii_lowercase());
    }
    None
}

/// Wii U 标题类型（依据 Title ID 高 32 位 `000500<TT>` 字节区分本体、更新档与 DLC）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WiiuTitleKind {
    Base,
    Demo,
    Homebrew,
    Update,
    Dlc,
    System,
    Unknown,
}

/// 按规范化后的 16 位 Wii U 标题 ID 分类。
pub fn classify_wiiu_title_id(tid: &str) -> WiiuTitleKind {
    let Some(norm) = normalize_wiiu_title_id(tid) else {
        return WiiuTitleKind::Unknown;
    };
    if !norm.starts_with("000500") {
        return WiiuTitleKind::Unknown;
    }
    match &norm[6..8] {
        "00" => WiiuTitleKind::Base,
        "02" => WiiuTitleKind::Demo,
        "0f" => WiiuTitleKind::Homebrew,
        "0e" => WiiuTitleKind::Update,
        "0c" => WiiuTitleKind::Dlc,
        "10" | "1b" | "30" => WiiuTitleKind::System,
        _ => WiiuTitleKind::Unknown,
    }
}

/// 该 Wii U 标题 ID 是否属于更新档（`0005000e`）、DLC（`0005000c`）或系统数据，不应单独列为游戏。
pub fn wiiu_is_addon_or_system_title_id(tid: &str) -> bool {
    matches!(
        classify_wiiu_title_id(tid),
        WiiuTitleKind::Update | WiiuTitleKind::Dlc | WiiuTitleKind::System
    )
}

/// 将本体 / 更新档（`0005000e`）/ DLC（`0005000c`）的 Wii U 标题 ID 归一化为对应的基础游戏标题 ID。
pub fn wiiu_base_title_id(tid: &str) -> Option<String> {
    let norm = normalize_wiiu_title_id(tid)?;
    match classify_wiiu_title_id(&norm) {
        WiiuTitleKind::Base | WiiuTitleKind::Demo | WiiuTitleKind::Homebrew => Some(norm),
        WiiuTitleKind::Update | WiiuTitleKind::Dlc => Some(format!("00050000{}", &norm[8..])),
        WiiuTitleKind::System | WiiuTitleKind::Unknown => None,
    }
}

/// 从 Nintendo Wii U `title.tmd` 明文头解析 `(16 位十六进制标题 ID, title_version)`。
pub fn parse_tmd_info(bytes: &[u8]) -> Option<(String, u16)> {
    if bytes.len() < 4 {
        return None;
    }
    let sig_type = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let header_off = match sig_type {
        0x0001_0003 => 0x240usize, // RSA-4096 (4 + 512 + 60)
        0x0001_0004 => 0x140usize, // RSA-2048 (4 + 256 + 60)
        0x0001_0005 => 0x080usize, // ECDSA-SHA256 (4 + 60 + 64)
        _ => return None,
    };
    let tid_off = header_off + 0x4C;
    let slice = bytes.get(tid_off..tid_off + 8)?;
    let tid = u64::from_be_bytes(slice.try_into().ok()?);
    if (tid >> 48) != 0x0005 {
        return None;
    }
    let ver_off = header_off + 0x9C;
    let version = bytes
        .get(ver_off..ver_off + 2)
        .and_then(|s| s.try_into().ok())
        .map(u16::from_be_bytes)
        .unwrap_or(0);
    Some((normalize_wiiu_title_id(&format!("{tid:016x}"))?, version))
}

/// 从 Nintendo Wii U `title.tmd` 明文头解析 16 位十六进制标题编号（零密钥，仅读签名块后的 TitleID 字段）。
pub fn parse_tmd_title_id(bytes: &[u8]) -> Option<String> {
    parse_tmd_info(bytes).map(|(tid, _)| tid)
}

/// 从 Loadiine `code/app.xml` 解析 `(title_id, title_version)`（其中 `title_version` 为十六进制）。
pub fn parse_wiiu_app_xml(xml: &str) -> (Option<String>, Option<u16>) {
    let tid = parse_meta_xml_tag(xml, &["title_id"]).and_then(|raw| normalize_wiiu_title_id(&raw));
    let ver = parse_meta_xml_tag(xml, &["title_version"]).and_then(|raw| {
        let trimmed = raw
            .trim()
            .trim_start_matches("0x")
            .trim_start_matches("0X");
        u16::from_str_radix(trimmed, 16).ok()
    });
    (tid, ver)
}

/// 从 Loadiine `meta/meta.xml` 解析 `(title_id, title_version)`（十进制或 `0x` 十六进制）。
pub fn parse_wiiu_meta_xml(xml: &str) -> (Option<String>, Option<u16>) {
    let tid = parse_meta_xml_tag(xml, &["title_id"]).and_then(|raw| normalize_wiiu_title_id(&raw));
    let ver = parse_meta_xml_tag(xml, &["title_version"]).and_then(|raw| {
        let trimmed = raw.trim();
        if let Some(hex) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            u16::from_str_radix(hex, 16).ok()
        } else {
            trimmed.parse::<u16>().ok()
        }
    });
    (tid, ver)
}

/// 从文件名或目录名片段提取严格合格式的标题编号（如 `[PCSA00017]`、`00050000101c9400_v0`）。
pub fn extract_title_id_hint(platform: &str, text: &str) -> Option<String> {
    for token in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        match platform {
            "psv" => {
                if let Some(tid) = normalize_psv_title_id(token) {
                    return Some(tid);
                }
            }
            "wiiu" => {
                if let Some(tid) = normalize_wiiu_title_id(token) {
                    if tid.starts_with("0005000") {
                        return Some(tid);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// 字节流 SHA-256 十六进制摘要（存档完整性校验）
pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 流式计算本地文件 SHA-256 十六进制摘要（1 MiB 缓冲，供固件与大体积镜像复用）。
pub fn hash_file(path: &Path) -> std::io::Result<String> {
    const BUF_LEN: usize = 1024 * 1024;
    let file = std::fs::File::open(path)?;
    let mut reader = BufReader::with_capacity(BUF_LEN, file);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; BUF_LEN];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Unix 秒级时间戳（存档更新时间）
pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Older manifests stored Unix seconds. New saves preserve subsecond order on the wire.
pub fn save_micros(value: u64) -> u64 {
    if value < 100_000_000_000 {
        value * 1_000_000
    } else {
        value
    }
}

pub fn save_time(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

#[derive(Clone, Debug)]
pub struct SaveArtifact {
    pub game_id: String,
    pub platform: String,
    pub core_id: String,
    pub slot: u32,
    pub content_hash: String,
    pub updated_at: u64,
    pub bytes: Vec<u8>,
}

impl SaveArtifact {
    pub fn new(game_id: &str, platform: &str, core_id: &str, slot: u32, bytes: Vec<u8>) -> Self {
        Self {
            game_id: game_id.to_owned(),
            platform: platform.to_owned(),
            core_id: core_id.to_owned(),
            slot,
            content_hash: hash_bytes(&bytes),
            updated_at: save_time(SystemTime::now()),
            bytes,
        }
    }

    /// 元数据 sidecar 文本格式（与本地/远端存储布局配套，勿随意变更）
    pub fn metadata(&self) -> String {
        format!(
            "game_id={}\nplatform={}\ncore_id={}\nslot={}\ncontent_hash={}\nupdated_at={}\n",
            self.game_id,
            self.platform,
            self.core_id,
            self.slot,
            self.content_hash,
            self.updated_at
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wiiu_tmd_plaintext_title_id() {
        let mut tmd = vec![0u8; 0x200];
        tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
        tmd[0x18C..0x194].copy_from_slice(&0x0005_0000_1014_3400u64.to_be_bytes());
        assert_eq!(
            parse_tmd_title_id(&tmd).as_deref(),
            Some("0005000010143400")
        );
        // 非 Wii U (0005xxxx) 前缀或未知签名类型应返回 None
        tmd[0x18C..0x194].copy_from_slice(&0x0001_0000_1014_3400u64.to_be_bytes());
        assert_eq!(parse_tmd_title_id(&tmd), None);
        assert_eq!(parse_tmd_title_id(&[0u8; 64]), None);

        // parse_tmd_info 与更新档/DLC 标题分类
        let mut upd_tmd = vec![0u8; 0x200];
        upd_tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
        upd_tmd[0x18C..0x194].copy_from_slice(&0x0005_000E_101C_9300u64.to_be_bytes());
        upd_tmd[0x1DC..0x1DE].copy_from_slice(&208u16.to_be_bytes());
        assert_eq!(
            parse_tmd_info(&upd_tmd),
            Some(("0005000e101c9300".to_owned(), 208))
        );
        assert_eq!(
            classify_wiiu_title_id("0005000e101c9300"),
            WiiuTitleKind::Update
        );
        assert_eq!(
            classify_wiiu_title_id("0005000c101c9300"),
            WiiuTitleKind::Dlc
        );
        assert_eq!(
            classify_wiiu_title_id("00050000101c9300"),
            WiiuTitleKind::Base
        );
        assert!(wiiu_is_addon_or_system_title_id("0005000e101c9300"));
        assert!(wiiu_is_addon_or_system_title_id("0005000c101c9300"));
        assert!(!wiiu_is_addon_or_system_title_id("00050000101c9300"));
        assert_eq!(
            wiiu_base_title_id("0005000e101c9300").as_deref(),
            Some("00050000101c9300")
        );
        assert_eq!(
            wiiu_base_title_id("0005000c101c9300").as_deref(),
            Some("00050000101c9300")
        );
        assert_eq!(
            parse_wiiu_app_xml("<app><title_id>0005000E101C9300</title_id><title_version>00D0</title_version></app>"),
            (Some("0005000e101c9300".to_owned()), Some(208))
        );
        assert_eq!(
            parse_wiiu_meta_xml("<menu><title_id>0005000C101C9300</title_id><title_version>80</title_version></menu>"),
            (Some("0005000c101c9300".to_owned()), Some(80))
        );
    }

    #[test]
    fn artifact_metadata_roundtrip_fields() {
        let artifact = SaveArtifact::new("game", "nes", "fceumm", 1, b"payload".to_vec());
        let meta = artifact.metadata();
        assert!(meta.contains("game_id=game\n"));
        assert!(meta.contains("platform=nes\n"));
        assert!(meta.contains("core_id=fceumm\n"));
        assert!(meta.contains("slot=1\n"));
        assert!(meta.contains("content_hash="));
        assert!(meta.contains("updated_at="));
    }
}
