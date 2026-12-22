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

impl BiosReport {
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
