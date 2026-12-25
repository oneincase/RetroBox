//! 全平台 BIOS / 固件巡检：每个平台一份需求表（必需 / 可选），按 BIOS 目录
//! 检查匹配，并支持递归搜索自动匹配。
//!
//! 候选路径都相对 BIOS（核心 system）目录；文件类按「文件名 + 大小」匹配
//! （sizes 为空 = 任意非空文件），目录类按「存在且非空」匹配。路径匹配
//! 大小写不敏感（macOS 默认卷不区分大小写；区分大小写的卷也能落到实际名）。

use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_INSPECT_SHA256_BYTES: u64 = 2 * 1024 * 1024;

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

/// 一项 BIOS/固件需求（一个平台可有多项；一项可以由多个候选路径满足）。
#[derive(Clone, Copy, Debug)]
pub struct BiosRequirement {
    /// 展示用名称（文件名或「任一」说明）
    pub label: &'static str,
    /// 相对 BIOS 目录的候选路径（第一个匹配到的即生效）
    pub candidates: &'static [&'static str],
    /// 允许的字节数；空 = 任意非空文件（目录类忽略）
    pub sizes: &'static [u64],
    /// true：候选是目录，存在且非空即匹配
    pub directory: bool,
    /// true：必需（缺失 / 大小错会让该平台不完整）
    pub required: bool,
}

pub struct PlatformBiosSpec {
    pub platform: &'static str,
    pub display_name: &'static str,
    pub requirements: &'static [BiosRequirement],
}

const fn req(
    label: &'static str,
    candidates: &'static [&'static str],
    sizes: &'static [u64],
    directory: bool,
    required: bool,
) -> BiosRequirement {
    BiosRequirement { label, candidates, sizes, directory, required }
}

const REQ_NDS: &[BiosRequirement] = &[
    req("bios7.bin", &["bios7.bin"], &[16 * 1024], false, true),
    req("bios9.bin", &["bios9.bin"], &[4 * 1024], false, true),
    req("firmware.bin", &["firmware.bin"], &[256 * 1024, 512 * 1024], false, true),
];
const REQ_NES: &[BiosRequirement] =
    &[req("disksys.rom", &["disksys.rom"], &[8192], false, false)];
const REQ_GBA: &[BiosRequirement] =
    &[req("gba_bios.bin", &["gba_bios.bin"], &[16384], false, false)];
const REQ_PCE: &[BiosRequirement] = &[req(
    "syscard3.pce",
    &["syscard3.pce", "syscard3.rom", "syscard3.bin"],
    &[],
    false,
    false,
)];
const REQ_ARCADE: &[BiosRequirement] =
    &[req("neogeo.zip", &["neogeo.zip"], &[], false, false)];
const REQ_PS1: &[BiosRequirement] = &[req(
    "scph5500/5501/5502.bin",
    &["scph5500.bin", "scph5501.bin", "scph5502.bin"],
    &[524288],
    false,
    false,
)];
const REQ_PSP: &[BiosRequirement] =
    &[req("PPSSPP/assets", &["PPSSPP/assets"], &[], true, true)];
const REQ_3DS: &[BiosRequirement] = &[
    req("3DS/aes_keys.txt", &["3DS/aes_keys.txt", "aes_keys.txt"], &[], false, true),
    req(
        "3DS/sysdata",
        &["3DS/sysdata", "citra-emu/sysdata", "sysdata"],
        &[],
        true,
        true,
    ),
];
const REQ_PCFX: &[BiosRequirement] =
    &[req("pcfx.rom", &["pcfx.rom"], &[1048576], false, true)];
const REQ_SEGACD: &[BiosRequirement] = &[req(
    "bios_CD_U/E/J.bin",
    &["bios_CD_U.bin", "bios_CD_E.bin", "bios_CD_J.bin"],
    &[131072],
    false,
    true,
)];
const REQ_SATURN: &[BiosRequirement] = &[req(
    "sega_101.bin / mpr-17933.bin",
    &["sega_101.bin", "mpr-17933.bin"],
    &[524288],
    false,
    true,
)];
const REQ_DC: &[BiosRequirement] = &[
    req("dc/dc_boot.bin", &["dc/dc_boot.bin", "dc_boot.bin"], &[], false, true),
    req("dc/dc_flash.bin", &["dc/dc_flash.bin", "dc_flash.bin"], &[], false, true),
];
const REQ_PS2: &[BiosRequirement] =
    &[req("pcsx2/bios", &["pcsx2/bios"], &[], true, true)];
const REQ_PSV: &[BiosRequirement] = &[
    req(
        "vita3k/firmware.pup",
        &["vita3k/firmware.pup", "vita3k/PSP2UPDAT.PUP"],
        &[],
        false,
        true,
    ),
    req("vita3k/preinst.pup", &["vita3k/preinst.pup"], &[], false, true),
    req("vita3k/font.pup", &["vita3k/font.pup"], &[], false, false),
];
const REQ_WIIU: &[BiosRequirement] = &[
    req("Cemu/keys.txt", &["Cemu/keys.txt", "cemu/keys.txt"], &[], false, false),
];

const fn spec(platform: &'static str, display_name: &'static str, requirements: &'static [BiosRequirement]) -> PlatformBiosSpec {
    PlatformBiosSpec { platform, display_name, requirements }
}

/// 全平台 BIOS / 固件需求表（按平台档案顺序；空需求 = 该平台无需 BIOS/固件）。
pub const PLATFORM_BIOS: &[PlatformBiosSpec] = &[
    spec("nes", "NES", REQ_NES),
    spec("nds", "NDS", REQ_NDS),
    spec("gb", "GB", &[]),
    spec("gba", "GBA", REQ_GBA),
    spec("snes", "SNES", &[]),
    spec("megadrive", "MD", &[]),
    spec("pce", "PCE", REQ_PCE),
    spec("arcade", "ARCADE", REQ_ARCADE),
    spec("ps1", "PS1", REQ_PS1),
    spec("psp", "PSP", REQ_PSP),
    spec("3ds", "3DS", REQ_3DS),
    spec("sms", "SMS", &[]),
    spec("gg", "GG", &[]),
    spec("atari2600", "2600", &[]),
    spec("wonderswan", "WS", &[]),
    spec("ngp", "NGP", &[]),
    spec("pcfx", "PC-FX", REQ_PCFX),
    spec("segacd", "CD", REQ_SEGACD),
    spec("32x", "32X", &[]),
    spec("saturn", "SATURN", REQ_SATURN),
    spec("dreamcast", "DC", REQ_DC),
    spec("n64", "N64", &[]),
    spec("gc", "GC", &[]),
    spec("ps2", "PS2", REQ_PS2),
    spec("flash", "FLASH", &[]),
    spec("java", "JAVA", &[]),
    spec("psv", "PSV", REQ_PSV),
    spec("wiiu", "WIIU", REQ_WIIU),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiosFileReport {
    pub platform: &'static str,
    pub display_name: &'static str,
    /// 需求展示名（文件名 / 任一说明）
    pub name: &'static str,
    pub required: bool,
    pub directory: bool,
    pub path: PathBuf,
    pub status: BiosFileStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BiosReport {
    pub directory: PathBuf,
    pub files: Vec<BiosFileReport>,
}

/// 逐段大小写不敏感地解析候选路径（找不到返回 None）。
fn resolve(directory: &Path, candidate: &str) -> Option<PathBuf> {
    let direct = directory.join(candidate);
    if direct.exists() {
        return Some(direct);
    }
    let mut current = directory.to_path_buf();
    for part in Path::new(candidate).components() {
        let wanted = part.as_os_str().to_string_lossy().to_lowercase();
        let mut found = None;
        if let Ok(entries) = fs::read_dir(&current) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().to_lowercase() == wanted {
                    found = Some(entry.path());
                    break;
                }
            }
        }
        current = found?;
    }
    Some(current)
}

/// 一项需求是否在目录里被满足（只查元数据，不读文件内容；供搜索评分用）。
fn requirement_matches(directory: &Path, requirement: &BiosRequirement) -> bool {
    for candidate in requirement.candidates {
        let Some(path) = resolve(directory, candidate) else { continue };
        let Ok(meta) = fs::metadata(&path) else { continue };
        if requirement.directory {
            if meta.is_dir()
                && fs::read_dir(&path).map(|mut it| it.next().is_some()).unwrap_or(false)
            {
                return true;
            }
        } else if meta.is_file() && (requirement.sizes.is_empty() || requirement.sizes.contains(&meta.len())) {
            return true;
        }
    }
    false
}

fn matched_count(directory: &Path) -> usize {
    PLATFORM_BIOS
        .iter()
        .flat_map(|spec| spec.requirements.iter())
        .filter(|requirement| requirement_matches(directory, requirement))
        .count()
}

fn evaluate(directory: &Path, requirement: &BiosRequirement) -> (PathBuf, BiosFileStatus) {
    let mut first_bad: Option<(PathBuf, u64, bool)> = None;
    for candidate in requirement.candidates {
        let Some(path) = resolve(directory, candidate) else { continue };
        let Ok(meta) = fs::metadata(&path) else { continue };
        if requirement.directory {
            if meta.is_dir() {
                let entries = fs::read_dir(&path).map(|it| it.count()).unwrap_or(0);
                if entries > 0 {
                    return (
                        path,
                        BiosFileStatus::Valid { sha256: String::new(), bytes: entries as u64 },
                    );
                }
                if first_bad.is_none() {
                    first_bad = Some((path, 0, true));
                }
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let bytes = meta.len();
        if requirement.sizes.is_empty() || requirement.sizes.contains(&bytes) {
            let sha = if bytes <= MAX_INSPECT_SHA256_BYTES {
                hex_sha256_file(&path).unwrap_or_default()
            } else {
                String::new()
            };
            return (path, BiosFileStatus::Valid { sha256: sha, bytes });
        }
        if first_bad.is_none() {
            first_bad = Some((path, bytes, false));
        }
    }
    match first_bad {
        Some((path, bytes, false)) => (
            path,
            BiosFileStatus::InvalidSize { actual: bytes, expected: requirement.sizes },
        ),
        Some((path, _, _)) => (path, BiosFileStatus::Missing),
        None => (directory.join(requirement.candidates[0]), BiosFileStatus::Missing),
    }
}

impl BiosReport {
    /// 检查 BIOS 目录下所有平台的 BIOS/固件需求。
    pub fn inspect(directory: impl AsRef<Path>) -> Self {
        let directory = directory.as_ref().to_path_buf();
        let mut files = Vec::new();
        for spec in PLATFORM_BIOS {
            for requirement in spec.requirements {
                let (path, status) = evaluate(&directory, requirement);
                files.push(BiosFileReport {
                    platform: spec.platform,
                    display_name: spec.display_name,
                    name: requirement.label,
                    required: requirement.required,
                    directory: requirement.directory,
                    path,
                    status,
                });
            }
        }
        Self { directory, files }
    }

    /// 从用户选择的文件夹开始自动搜索匹配的 BIOS/固件（含子目录，最多 4 层）：
    /// 按全平台需求表统计每个目录满足的条目数，取匹配最多的目录 inspect；
    /// 一个都没匹配上就检查所选目录本身。
    pub fn search(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        let mut best = (matched_count(root), root.to_path_buf());
        let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
        while let Some((dir, depth)) = queue.pop_front() {
            if depth >= 4 {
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

    /// 该平台必需项是否全部就绪（没有必需项的平台恒 true）。
    pub fn is_platform_ready(&self, platform: &str) -> bool {
        let mut any = false;
        for file in self.files.iter().filter(|file| file.platform == platform) {
            any = true;
            if file.required && !matches!(file.status, BiosFileStatus::Valid { .. }) {
                return false;
            }
        }
        let _ = any;
        true
    }

    /// 全部平台的必需项是否都就绪。
    pub fn is_complete(&self) -> bool {
        self.files
            .iter()
            .filter(|file| file.required)
            .all(|file| matches!(file.status, BiosFileStatus::Valid { .. }))
    }

    /// (已就绪必需项数, 必需项总数)
    pub fn required_counts(&self) -> (usize, usize) {
        let required: Vec<_> = self.files.iter().filter(|file| file.required).collect();
        let ok = required
            .iter()
            .filter(|file| matches!(file.status, BiosFileStatus::Valid { .. }))
            .count();
        (ok, required.len())
    }

    pub fn summary(&self) -> String {
        self.summary_localized(false)
    }

    pub fn summary_localized(&self, en: bool) -> String {
        let (ok, total) = self.required_counts();
        let missing_platforms: Vec<&str> = PLATFORM_BIOS
            .iter()
            .filter(|spec| !spec.requirements.is_empty() && !self.is_platform_ready(spec.platform))
            .map(|spec| spec.display_name)
            .collect();
        if ok == total {
            if en {
                format!(
                    "All required firmware ready ({ok}/{total}) · {}",
                    self.directory.display()
                )
            } else {
                format!(
                    "全部必需固件就绪（{ok}/{total}） · {}",
                    self.directory.display()
                )
            }
        } else if en {
            format!(
                "{ok}/{total} required firmware ready · Missing: {} · {}",
                missing_platforms.join(" "),
                self.directory.display()
            )
        } else {
            format!(
                "{ok}/{total} 必需固件就绪 · 缺失: {} · {}",
                missing_platforms.join(" "),
                self.directory.display()
            )
        }
    }

    pub fn details(&self) -> String {
        self.files
            .iter()
            .map(|file| match &file.status {
                BiosFileStatus::Missing => format!("{}/{}: missing", file.platform, file.name),
                BiosFileStatus::InvalidSize { actual, expected } => format!(
                    "{}/{}: {} bytes (expected {:?})",
                    file.platform, file.name, actual, expected
                ),
                BiosFileStatus::Valid { sha256, bytes } => {
                    if sha256.is_empty() {
                        format!("{}/{}: {} bytes", file.platform, file.name, bytes)
                    } else {
                        format!(
                            "{}/{}: {} bytes sha256={}",
                            file.platform,
                            file.name,
                            bytes,
                            &sha256[..sha256.len().min(12)]
                        )
                    }
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn hex_sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "retrobox-bios-{tag}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reports_missing_and_invalid_files() {
        let dir = temp_dir("missing");
        fs::write(dir.join("bios7.bin"), [0u8; 1]).unwrap();
        let report = BiosReport::inspect(&dir);
        assert!(!report.is_platform_ready("nds"));
        assert!(!report.is_complete());
        let find = |platform: &str, name: &str| {
            report
                .files
                .iter()
                .find(|file| file.platform == platform && file.name == name)
                .unwrap_or_else(|| panic!("missing {platform}/{name}"))
        };
        assert!(matches!(
            find("nds", "bios7.bin").status,
            BiosFileStatus::InvalidSize { .. }
        ));
        assert!(matches!(find("nds", "bios9.bin").status, BiosFileStatus::Missing));
        // 没有必需项的 platform 恒 ready
        assert!(report.is_platform_ready("nes"));
        assert!(report.is_platform_ready("gb"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn every_platform_has_a_spec_and_requirements_match_the_profiles() {
        for profile in retrobox_domain::platform::PROFILES {
            assert!(
                PLATFORM_BIOS.iter().any(|spec| spec.platform == profile.id),
                "PLATFORM_BIOS 缺少平台 {}",
                profile.id
            );
            let spec = PLATFORM_BIOS.iter().find(|spec| spec.platform == profile.id).unwrap();
            assert_eq!(spec.display_name, profile.display_name);
        }
    }

    #[test]
    fn all_platform_bios_are_detected_and_case_insensitive() {
        let dir = temp_dir("all");
        // Sega CD：大写文件名也要匹配到小写候选
        fs::write(dir.join("BIOS_CD_E.bin"), vec![0u8; 131072]).unwrap();
        // PC-FX
        fs::write(dir.join("pcfx.rom"), vec![0u8; 1048576]).unwrap();
        // 3DS
        fs::create_dir_all(dir.join("3DS/sysdata")).unwrap();
        fs::write(dir.join("3DS/aes_keys.txt"), b"key").unwrap();
        fs::write(dir.join("3DS/sysdata/shared_font.bin"), [0u8; 4]).unwrap();
        // PS2 / PSP：目录型需求
        fs::create_dir_all(dir.join("pcsx2/bios")).unwrap();
        fs::write(dir.join("pcsx2/bios/SCPH-70004.BIN"), [0u8; 8]).unwrap();
        fs::create_dir_all(dir.join("PPSSPP/assets")).unwrap();
        fs::write(dir.join("PPSSPP/assets/font.ttf"), [0u8; 4]).unwrap();
        // PS1 BIOS
        fs::write(dir.join("scph5501.bin"), vec![0u8; 524288]).unwrap();
        // PSV 固件（preinst/firmware）
        fs::create_dir_all(dir.join("vita3k")).unwrap();
        fs::write(dir.join("vita3k/firmware.pup"), [0u8; 16]).unwrap();
        fs::write(dir.join("vita3k/preinst.pup"), [0u8; 16]).unwrap();

        // Wii U (keys.txt 可选) + 常规就绪检查
        let report = BiosReport::inspect(&dir);
        for platform in ["segacd", "pcfx", "3ds", "ps2", "psp", "ps1", "psv", "wiiu"] {
            assert!(report.is_platform_ready(platform), "{platform} 应就绪: {}", report.details());
        }
        assert!(!report.is_platform_ready("saturn"));
        assert!(!report.is_platform_ready("dreamcast"));
        assert!(!report.is_complete());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn skips_sha256_on_large_firmware_files_to_keep_inspect_fast() {
        let dir = temp_dir("large-pup");
        fs::create_dir_all(dir.join("vita3k")).unwrap();
        let big = dir.join("vita3k/firmware.pup");
        let f = fs::File::create(&big).unwrap();
        f.set_len(MAX_INSPECT_SHA256_BYTES + 4096).unwrap();

        let report = BiosReport::inspect(&dir);
        let entry = report
            .files
            .iter()
            .find(|file| file.platform == "psv" && file.name == "vita3k/firmware.pup")
            .unwrap();
        assert_eq!(
            entry.status,
            BiosFileStatus::Valid {
                sha256: String::new(),
                bytes: MAX_INSPECT_SHA256_BYTES + 4096,
            }
        );
        assert!(report.details().contains("vita3k/firmware.pup: 2101248 bytes"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn search_finds_best_nested_match_and_falls_back_to_root() {
        let dir = temp_dir("search");
        let nested = dir.join("firmware").join("nds");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("bios7.bin"), vec![0u8; 16 * 1024]).unwrap();
        fs::write(nested.join("bios9.bin"), vec![0u8; 4 * 1024]).unwrap();
        fs::write(nested.join("firmware.bin"), vec![0u8; 256 * 1024]).unwrap();
        // 旁边放一个同名但大小错误的干扰文件，不得算匹配
        fs::write(dir.join("bios7.bin"), [0u8; 3]).unwrap();
        let report = BiosReport::search(&dir);
        assert_eq!(report.directory, nested);
        assert!(report.is_platform_ready("nds"));
        // 空目录：回退到所选目录本身（全部 Missing）
        let empty = dir.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let report = BiosReport::search(&empty);
        assert_eq!(report.directory, empty);
        assert!(!report.is_platform_ready("nds"));
        let zh = report.summary_localized(false);
        let en = report.summary_localized(true);
        assert!(zh.contains("缺失"), "zh summary: {zh}");
        assert!(en.contains("Missing:"), "en summary: {en}");
        let _ = fs::remove_dir_all(dir);
    }
}
