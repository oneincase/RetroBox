//! Stage only the files required by the selected driver, never the user's ROM directory.
use retrobox_domain::netplay::{isolated_arcade_path, ArcadeRoute, LanIsolationConfig};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use std::io::{Read, Write};

#[derive(Default)]
struct Driver {
    parents: Vec<&'static str>,
    bios: Vec<&'static str>,
    disks: Vec<&'static str>,
}

// Generated from the pinned builds, never from paths received over the network.
fn driver(set: &str, route: ArcadeRoute) -> Driver {
    let tag = if route == ArcadeRoute::Mame {
        "ma"
    } else {
        "fb"
    };
    for row in include_str!("arcade-deps.tsv").lines().skip(1) {
        let mut fields = row.split('\t');
        if fields.next() != Some(tag) {
            continue;
        }
        let mut list = || fields.next().unwrap().split(',').filter(|s| !s.is_empty());
        let (parents, bios, disks) = (list(), list(), list());
        if list().any(|id| id == set) {
            return Driver {
                parents: parents.collect(),
                bios: bios.collect(),
                disks: disks.collect(),
            };
        }
    }
    Driver::default()
}

/// Try self-contained archives before adding neighbors. Disks are separate media.
pub fn dependency_attempts(set: &str, route: ArcadeRoute) -> &'static [bool] {
    let d = driver(set, route);
    if !d.disks.is_empty() {
        &[true]
    } else if !d.parents.is_empty()
        || d.bios
            .iter()
            .any(|&b| b != "neogeo" || route == ArcadeRoute::Mame)
    {
        &[false, true]
    } else {
        &[false]
    }
}

pub fn dependency_hint(set: &str, route: ArcadeRoute) -> String {
    let d = driver(set, route);
    let mut parts = Vec::new();
    if !d.parents.is_empty() {
        parts.push(format!("父集 {}", d.parents.join("、")));
    }
    if !d.bios.is_empty() {
        parts.push(format!("BIOS {}", d.bios.join("、")));
    }
    for disk in d.disks {
        parts.push(format!("{set}/{disk}.chd"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("（{}）", parts.join("，"))
    }
}

pub fn mame_pgm(set: &str) -> bool {
    driver(set, ArcadeRoute::Mame).bios.contains(&"pgm")
}

pub fn board_rom(set: &str) -> Option<&'static str> {
    driver(set, ArcadeRoute::FbNeo).bios.first().copied()
}

fn child(dir: &Path, name: &str, directory: bool) -> io::Result<Option<PathBuf>> {
    let Some(path) = retrobox_domain::find_ci_child(dir, name) else {
        return Ok(None);
    };
    let meta = path.symlink_metadata()?;
    if meta.file_type().is_symlink()
        || !(if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        })
    {
        return Err(io::Error::other(format!(
            "街机依赖必须是普通文件或目录：{name}"
        )));
    }
    Ok(Some(path))
}

fn archive(dir: &Path, id: &str, route: ArcadeRoute) -> io::Result<Option<(PathBuf, String)>> {
    for ext in ["zip", "7z"] {
        let name = format!("{id}.{ext}");
        if let Some(path) = child(dir, &name, false)? {
            if ext == "7z" && route == ArcadeRoute::Mame && !cfg!(target_os = "macos") {
                return Err(io::Error::other(format!("MAME 联机需要 {id}.zip")));
            }
            return Ok(Some((path, name)));
        }
    }
    Ok(None)
}

fn disk(
    dir: &Path,
    set: &str,
    d: &Driver,
    index: usize,
    route: ArcadeRoute,
) -> io::Result<PathBuf> {
    let name = format!("{}.chd", d.disks[index]);
    for id in std::iter::once(set).chain(d.parents.iter().copied()) {
        if let Some(folder) = child(dir, id, true)? {
            if let Some(path) = child(&folder, &name, false)? {
                return Ok(path);
            }
            if route != ArcadeRoute::Mame && index == 0 && id == set {
                if let Some(path) = child(&folder, &format!("{set}.chd"), false)? {
                    return Ok(path);
                }
            }
        }
    }
    child(dir, &name, false)?.ok_or_else(|| io::Error::other(format!("缺少磁盘镜像 {set}/{name}")))
}

// Commit to canonical relative names and exact source bytes, not absolute paths,
// timestamps or the ZIP produced by the macOS converter. Never link writable disks.
fn copy_dependency(src: &Path, dst: &Path, name: &str, digest: &mut Sha256) -> io::Result<()> {
    let mut input = fs::File::open(src)?;
    let mut output = fs::File::create_new(dst)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
    }
    if output.metadata()?.len() == 0 {
        return Err(io::Error::other(format!("空的街机依赖：{name}")));
    }
    digest.update((name.len() as u32).to_be_bytes());
    digest.update(name.as_bytes());
    digest.update(hash.finalize());
    Ok(())
}

fn stage_dependencies(rom: &Path, staged: &Path, route: ArcadeRoute) -> io::Result<[u8; 32]> {
    let set = staged
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(super::invalid)?;
    let dir = rom.parent().ok_or_else(super::invalid)?;
    let root = staged.parent().ok_or_else(super::invalid)?;
    let d = driver(set, route);
    let mut hash = Sha256::new();
    hash.update(b"retrobox-arcade-files-v1");
    let mut found = false;
    let mut missing = Vec::new();
    for &id in d.parents.iter().chain(&d.bios) {
        // Neo Geo on FBNeo keeps its original, dedicated BIOS fingerprint.
        if id == "neogeo" && route != ArcadeRoute::Mame {
            continue;
        }
        let Some((src, name)) = archive(dir, id, route)? else {
            missing.push(format!("{id}.zip"));
            continue;
        };
        let dst = root.join(&name);
        copy_dependency(&src, &dst, &name, &mut hash)?;
        #[cfg(target_os = "macos")]
        if route == ArcadeRoute::Mame && name.ends_with(".7z") {
            mame_zip(&dst)?;
        }
        found = true;
    }
    if !d.disks.is_empty() {
        fs::create_dir(root.join(set))?;
        for (i, id) in d.disks.iter().enumerate() {
            let src = disk(dir, set, &d, i, route)?;
            let name = format!("{set}/{id}.chd");
            copy_dependency(&src, &root.join(&name), &name, &mut hash)?;
            found = true;
        }
    }
    if !found {
        return Err(io::Error::other(format!(
            "未找到父集或 BIOS：{}",
            missing.join("、")
        )));
    }
    Ok(hash.finalize().into())
}

pub fn stage(
    iso: &LanIsolationConfig,
    rom: &Path,
    route: ArcadeRoute,
    extras: bool,
) -> io::Result<(PathBuf, Option<[u8; 32]>)> {
    if route == ArcadeRoute::Mame
        && !cfg!(target_os = "macos")
        && rom
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("7z"))
    {
        return Err(io::Error::other("MAME 联机请使用 ZIP 归档"));
    }
    let staged =
        isolated_arcade_path(iso, rom).ok_or_else(|| io::Error::other("街机归档格式错误"))?;
    let bios = if route == ArcadeRoute::NeoGeo {
        Some(
            archive(rom.parent().ok_or_else(super::invalid)?, "neogeo", route)?.ok_or_else(
                || io::Error::other("Neo Geo 联机需要同目录的 neogeo.zip 或 neogeo.7z"),
            )?,
        )
    } else {
        None
    };
    fs::create_dir(iso.cache_dir.join("arcade"))?;
    fs::copy(rom, &staged)?;
    if let Some((bios, name)) = bios {
        fs::copy(bios, staged.with_file_name(name))?;
    }
    let digest = extras
        .then(|| stage_dependencies(rom, &staged, route))
        .transpose()?;
    #[cfg(target_os = "macos")]
    if route == ArcadeRoute::Mame && staged.extension().is_some_and(|ext| ext == "7z") {
        return Ok((mame_zip(&staged)?, digest));
    }
    Ok((staged, digest))
}

// MAME 2003-Plus expects ZIP. Stream the macOS archive converter directly into
// the sandbox, so no archive member can select an output path. The original
// archive stays available for the session's content fingerprint.
#[cfg(target_os = "macos")]
fn mame_zip(path: &Path) -> io::Result<PathBuf> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    // Some combined clone sets are over 300 MiB. Use fast deflate and
    // bound the actual converter output even when the input archive is small.
    const LIMIT: u64 = 512 * 1024 * 1024;
    let zip = path.with_extension("zip");
    let mut output = fs::File::create_new(&zip)?;
    let mut input = std::ffi::OsString::from("@");
    input.push(path);
    let mut child = Command::new("/usr/bin/bsdtar")
        .args([
            "-cf",
            "-",
            "--format",
            "zip",
            "--options",
            "zip:compression=deflate,zip:compression-level=1",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let copied = io::copy(
        &mut child.stdout.take().unwrap().take(LIMIT + 1),
        &mut output,
    );
    if !matches!(copied, Ok(1..=LIMIT)) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if matches!(copied, Ok(n) if n > LIMIT) {
        return Err(io::Error::other(
            "MAME 临时转换超过 512 MiB，请提供 ZIP 归档",
        ));
    }
    if !status.success() || !(1..=LIMIT).contains(&copied?) {
        return Err(io::Error::other("MAME 临时转换失败，请使用完整 ZIP 游戏集"));
    }
    Ok(zip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neo_geo_stages_only_the_selected_set_and_one_bios() {
        let temp = tempfile::tempdir().unwrap();
        let rom = temp.path().join("KOF97.7z");
        fs::write(&rom, b"fixture").unwrap();
        let iso = LanIsolationConfig::create_under_temp("test-neo-staging", 2).unwrap();
        assert!(stage(&iso, &rom, ArcadeRoute::NeoGeo, false)
            .unwrap_err()
            .to_string()
            .contains("neogeo.zip"));
        fs::write(temp.path().join("neogeo.7z"), b"fallback").unwrap();
        fs::write(temp.path().join("neogeo.zip"), b"selected").unwrap();
        fs::write(temp.path().join("other.zip"), b"excluded").unwrap();
        let (staged, _) = stage(&iso, &rom, ArcadeRoute::NeoGeo, false).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"fixture");
        assert_eq!(
            fs::read(staged.with_file_name("neogeo.zip")).unwrap(),
            b"selected"
        );
        assert_eq!(fs::read_dir(staged.parent().unwrap()).unwrap().count(), 2);
        iso.cleanup().unwrap();
        assert!(rom.is_file());
    }

    #[test]
    fn driver_index_has_only_local_names_and_no_duplicate_sets() {
        let mut seen = std::collections::HashSet::new();
        for row in include_str!("arcade-deps.tsv").lines().skip(1) {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(fields.len(), 5);
            for id in fields[1..]
                .iter()
                .flat_map(|v| v.split(','))
                .filter(|v| !v.is_empty())
            {
                assert!(
                    id.len() <= 64
                        && id
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b' ')),
                    "{id}"
                );
            }
            for id in fields[4].split(',') {
                assert!(seen.insert((fields[0], id)), "{id}");
            }
        }
    }

    #[test]
    fn clone_parent_and_board_are_hashed_only_in_dependency_mode() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let rom = dir.join("kovplus.zip");
        fs::write(&rom, b"clone").unwrap();
        fs::write(dir.join("KOV.ZIP"), b"parent").unwrap();
        fs::write(dir.join("pgm.zip"), b"board").unwrap();
        fs::write(dir.join("unrelated.zip"), b"unused").unwrap();
        let run = |extras| {
            let iso = LanIsolationConfig::create_under_temp("arcade-deps-test", 2).unwrap();
            let (path, digest) = stage(&iso, &rom, ArcadeRoute::Mame, extras).unwrap();
            assert_eq!(
                fs::read_dir(path.parent().unwrap()).unwrap().count(),
                if extras { 3 } else { 1 }
            );
            iso.cleanup().unwrap();
            digest
        };
        assert_eq!(run(false), None);
        let first = run(true).unwrap();
        fs::write(dir.join("unrelated.zip"), b"other").unwrap();
        assert_eq!(run(true), Some(first));
        fs::write(dir.join("pgm.zip"), b"new").unwrap();
        let second = run(true).unwrap();
        assert_ne!(first, second);
        fs::write(dir.join("KOV.ZIP"), b"changed").unwrap();
        assert_ne!(run(true), Some(second));
    }

    #[test]
    fn disk_must_exist_and_is_copied_under_driver_for_both_cores() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let rom = dir.join("primrag2.zip");
        fs::write(&rom, b"game").unwrap();
        fs::write(dir.join("coh1000w.zip"), b"bios").unwrap();
        fs::create_dir(dir.join("primrag2")).unwrap();
        let disk = dir.join("primrag2/primrag2.chd");
        for route in [ArcadeRoute::Mame, ArcadeRoute::FbNeo] {
            assert_eq!(dependency_attempts("primrag2", route), &[true]);
            let iso = LanIsolationConfig::create_under_temp("test-missing-chd", 2).unwrap();
            assert!(stage(&iso, &rom, route, true)
                .unwrap_err()
                .to_string()
                .contains("primrag2.chd"));
            iso.cleanup().unwrap();
            let capture = |data: &[u8]| {
                fs::write(&disk, data).unwrap();
                let iso = LanIsolationConfig::create_under_temp("test-hash-chd", 2).unwrap();
                let (path, digest) = stage(&iso, &rom, route, true).unwrap();
                let copy = path.with_file_name("primrag2").join("primrag2.chd");
                assert_eq!(fs::read(&copy).unwrap(), data);
                fs::write(copy, b"isolated").unwrap();
                assert_eq!(fs::read(&disk).unwrap(), data);
                iso.cleanup().unwrap();
                digest.unwrap()
            };
            assert_ne!(capture(b"disk1"), capture(b"disk2"));
            fs::remove_file(&disk).unwrap();
        }
    }

    #[test]
    fn parent_disk_and_multiple_disks_have_canonical_destinations() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let rom = dir.join("kof2002umj.zip");
        fs::write(&rom, b"clone").unwrap();
        fs::create_dir(dir.join("kof2002um")).unwrap();
        fs::write(dir.join("kof2002um/nandj_u101.chd"), b"parent").unwrap();
        fs::write(dir.join("nandj_u102.chd"), b"flat").unwrap();
        let iso = LanIsolationConfig::create_under_temp("test-multi-chd", 2).unwrap();
        let (path, _) = stage(&iso, &rom, ArcadeRoute::FbNeo, true).unwrap();
        let folder = path.with_file_name("kof2002umj");
        assert_eq!(fs::read(folder.join("nandj_u101.chd")).unwrap(), b"parent");
        assert_eq!(fs::read(folder.join("nandj_u102.chd")).unwrap(), b"flat");
        iso.cleanup().unwrap();
    }
}
