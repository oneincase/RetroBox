//! 存档工件领域模型与槽位语义：即时存档/自动存档共用的数据结构与完整性
//! 计算。存档管理器（槽位策略、电池存档、迁移）后续在 `retrobox-save`
//! crate 实现，同步引擎与模拟器运行时共享本模块类型。

use sha2::{Digest, Sha256};
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// 自动存档槽位号（手动槽位为 0-2）
pub const AUTO_SLOT: u32 = 99;

/// 字节流 SHA-256 十六进制摘要（存档完整性校验）
pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 流式计算本地文件 SHA-256 十六进制摘要（64 KiB 缓冲，供固件与大体积镜像复用）。
pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let file = std::fs::File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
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
            updated_at: now_seconds(),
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
