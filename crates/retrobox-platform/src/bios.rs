use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BiosFileStatus {
    Valid {
        sha256: String,
        bytes: u64,
    },
    Missing,
    InvalidSize {
        actual: u64,
        expected: &'static [u64],
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiosFileReport {
    pub name: &'static str,
    pub status: BiosFileStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiosReport {
    pub directory: PathBuf,
    pub files: Vec<BiosFileReport>,
}

const REQUIRED: &[(&str, &[u64])] = &[
    ("bios7.bin", &[16 * 1024]),
    ("bios9.bin", &[4 * 1024]),
    ("firmware.bin", &[256 * 1024, 512 * 1024]),
];

/// 一个目录里按「文件名 + 期望大小」匹配上的固件数量。
fn matched_count(directory: &Path) -> usize {
    REQUIRED
        .iter()
        .filter(|(name, sizes)| {
            fs::metadata(directory.join(name))
                .map(|meta| sizes.contains(&meta.len()))
                .unwrap_or(false)
        })
        .count()
}

impl BiosReport {
    /// 从用户选择的文件夹开始自动搜索匹配的 BIOS/固件（含子目录，最多 4 层）：
    /// 文件名 + 大小都对（bios7.bin 16 KiB、bios9.bin 4 KiB、firmware.bin
    /// 256/512 KiB）才算匹配；取匹配数量最多的目录做 inspect，一个都没匹配上
    /// 就检查所选目录本身。
    pub fn search(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        let mut best = (matched_count(root), root.to_path_buf());
        let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
        while let Some((dir, depth)) = queue.pop_front() {
            if depth >= 4 || best.0 == REQUIRED.len() {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let count = matched_count(&path);
                    if count > best.0 || (count == best.0 && count > 0 && path < best.1) {
                        best = (count, path.clone());
                    }
                    queue.push_back((path, depth + 1));
                }
            }
        }
        Self::inspect(best.1)
    }

    pub fn inspect(directory: impl AsRef<Path>) -> Self {
        let directory = directory.as_ref().to_path_buf();
        let files = REQUIRED
            .iter()
            .map(|(name, expected)| {
                let path = directory.join(name);
                let status = match fs::read(&path) {
                    Ok(bytes) if expected.contains(&(bytes.len() as u64)) => {
                        BiosFileStatus::Valid {
                            sha256: hex_sha256(&bytes),
                            bytes: bytes.len() as u64,
                        }
                    }
                    Ok(bytes) => BiosFileStatus::InvalidSize {
                        actual: bytes.len() as u64,
                        expected,
                    },
                    Err(_) => BiosFileStatus::Missing,
                };
                BiosFileReport { name, status }
            })
            .collect();
        Self { directory, files }
    }

    pub fn is_complete(&self) -> bool {
        self.files
            .iter()
            .all(|file| matches!(file.status, BiosFileStatus::Valid { .. }))
    }

    /// melonDS can generate a default firmware image. The two ARM BIOS files
    /// are the required executable BIOS components for booting a cartridge.
    pub fn is_bootable(&self) -> bool {
        self.files
            .iter()
            .filter(|file| file.name == "bios7.bin" || file.name == "bios9.bin")
            .all(|file| matches!(file.status, BiosFileStatus::Valid { .. }))
    }

    pub fn summary(&self) -> String {
        let missing = self
            .files
            .iter()
            .filter(|f| matches!(f.status, BiosFileStatus::Missing))
            .count();
        let invalid = self
            .files
            .iter()
            .filter(|f| matches!(f.status, BiosFileStatus::InvalidSize { .. }))
            .count();
        if self.is_complete() && missing == 0 && invalid == 0 {
            return format!("完整 · {}", self.directory.display());
        }
        if self.is_bootable() && invalid == 0 && missing == 1 {
            return format!(
                "ARM BIOS 可启动，固件将自动生成 · {}",
                self.directory.display()
            );
        }
        let mut parts = Vec::new();
        if missing > 0 {
            parts.push(format!("缺失 {missing}"));
        }
        if invalid > 0 {
            parts.push(format!("大小错误 {invalid}"));
        }
        format!("{} · {}", parts.join("，"), self.directory.display())
    }

    pub fn details(&self) -> String {
        self.files
            .iter()
            .map(|file| match &file.status {
                BiosFileStatus::Missing => format!("{}: missing", file.name),
                BiosFileStatus::InvalidSize { actual, expected } => {
                    format!("{}: {} bytes (expected {:?})", file.name, actual, expected)
                }
                BiosFileStatus::Valid { sha256, bytes } => {
                    format!("{}: {} bytes sha256={}", file.name, bytes, &sha256[..12])
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn search_finds_best_nested_match_and_falls_back_to_root() {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-bios-search-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested = dir.join("firmware").join("nds");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("bios7.bin"), vec![0u8; 16 * 1024]).unwrap();
        fs::write(nested.join("bios9.bin"), vec![0u8; 4 * 1024]).unwrap();
        fs::write(nested.join("firmware.bin"), vec![0u8; 256 * 1024]).unwrap();
        // 旁边放一个同名但大小错误的干扰文件，不得算匹配
        fs::write(dir.join("bios7.bin"), [0u8; 3]).unwrap();
        let report = BiosReport::search(&dir);
        assert_eq!(report.directory, nested);
        assert!(report.is_complete());
        // 空目录：回退到所选目录本身（全部 Missing）
        let empty = dir.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let report = BiosReport::search(&empty);
        assert_eq!(report.directory, empty);
        assert!(!report.is_complete());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn reports_missing_and_invalid_files() {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-bios-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("bios7.bin"), [0u8; 1]).unwrap();
        let report = BiosReport::inspect(&dir);
        assert!(!report.is_complete());
        assert!(matches!(
            report.files[0].status,
            BiosFileStatus::InvalidSize { .. }
        ));
        assert!(matches!(report.files[1].status, BiosFileStatus::Missing));
        let _ = fs::remove_dir_all(dir);
    }
}
