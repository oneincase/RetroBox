// Run only with a verified RC1 app bundle and a locally supplied battery game.
use retrobox_domain::save::{hash_bytes, hash_file};
use retrobox_emulator::runtime::core_process::Remote;
use retrobox_sync::sync::{battery::nes_id, LocalFolderProvider, SyncEngine};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[test]
#[ignore = "needs the public macOS RC1 bundle and a user-provided battery-backed NES game"]
fn public_worker_to_current_restart() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("rc1");
    let new = temp.path().join("migrated");
    let rom = temp.path().join("sample.nes");
    fs::copy(env::var_os("RETROBOX_NES_ROM").unwrap(), &rom).unwrap();
    assert!(env::var_os("RETROBOX_NES_CORE").is_none());
    let bundle = PathBuf::from(env::var_os("RETROBOX_RC1_APP").unwrap());
    let rc1 = bundle.join("Contents/MacOS/retrobox");
    let shipped = bundle.join("Contents/Resources/fceumm_libretro.dylib");
    assert_eq!(
        hash_file(&shipped).unwrap(),
        "1d79ef3c5d12ef14c781ea89b65fa0f0c928b51e8c4eb0cf43c706f91f68ac80"
    );
    let packaged = env::var_os("RETROBOX_TEST_BINARY");
    let current = packaged
        .as_deref()
        .map(Path::new)
        .unwrap_or_else(|| Path::new(env!("CARGO_BIN_EXE_retrobox")));
    assert!(current.is_absolute() && current.is_file());
    let id = nes_id(&hash_file(&rom).unwrap()).unwrap();
    let store = |dir: &Path| SyncEngine::new(LocalFolderProvider::new(dir).unwrap());
    let boot = |exe: &Path, dir: &Path| {
        let bios = dir.join("bios");
        let saves = dir.join("core-saves/nes");
        fs::create_dir_all(&bios).unwrap();
        fs::create_dir_all(&saves).unwrap();
        Remote::start_with_dirs(exe, &rom, &bios, Some(&saves), "nes", Default::default()).unwrap()
    };
    let worker = boot(&rc1, &old);
    eprintln!("public worker: {}", worker.identity);
    for i in 0..480 {
        worker
            .frame(if (i % 120) < 12 { 8 } else { 0 }, None)
            .unwrap();
    }
    let bytes = worker.save().unwrap();
    let battery = worker.sram_snapshot().unwrap();
    assert!(!bytes.is_empty() && !battery.is_empty());
    // Freeze the on-disk RC1 format (68ba877a), including second-based timestamps.
    // Generating this through the current writer would mask format regressions.
    let local = old.join("local");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join(format!("{id}_slot1.sav")), &bytes).unwrap();
    let meta = format!(
        "game_id={id}\nplatform=nes\ncore_id={}\nslot=1\ncontent_hash={}\nupdated_at=1798351200\n",
        worker.identity,
        hash_bytes(&bytes)
    );
    fs::write(local.join(format!("{id}_slot1.meta")), &meta).unwrap();
    fs::create_dir_all(old.join("sram")).unwrap();
    let ram = PathBuf::from(format!("sram/{id}.srm"));
    fs::write(old.join(&ram), &battery).unwrap();
    let expected = worker.frame(0, None).unwrap().image.unwrap();
    worker.shutdown_and_wait();
    drop(worker);
    assert!(Command::new(current)
        .arg("--migrate-rc1-data")
        .arg(&old)
        .arg(&new)
        .status()
        .unwrap()
        .success());
    let read = |slot| {
        retrobox_save::probe_launch_slot(&store(&new), &id, slot)
            .unwrap()
            .unwrap()
    };
    let migrated = read(1);
    assert_eq!(migrated.bytes, bytes);
    let resumed = boot(current, &new);
    eprintln!(
        "new worker: {}, state {} bytes, SRAM {} bytes",
        resumed.identity,
        bytes.len(),
        battery.len()
    );
    assert_ne!(migrated.core_id, resumed.identity);
    retrobox_save::validate_state_compatibility(&migrated, &id, "nes", Some(&resumed.identity))
        .unwrap();
    let restored = fs::read(new.join(&ram)).unwrap();
    assert!(resumed.restore_sram(&restored));
    assert_eq!(resumed.sram_snapshot().unwrap(), battery);
    resumed.restore(Some(&migrated.bytes)).unwrap();
    let frame = resumed.frame(0, None).unwrap().image.unwrap();
    assert!(frame == expected, "first post-load frame differs");
    for _ in 0..90 {
        resumed.frame(1 << 8, None).unwrap();
    }
    let next = resumed.save().unwrap();
    assert!(next != bytes);
    retrobox_save::save_local_slot(&store(&new), &id, "nes", &resumed.identity, 2, next).unwrap();
    let expected = resumed.frame(0, None).unwrap().image.unwrap();
    resumed.shutdown_and_wait();
    drop(resumed);
    let restart = boot(current, &new);
    restart.restore(Some(&read(2).bytes)).unwrap();
    assert!(
        restart.frame(0, None).unwrap().image.unwrap() == expected,
        "restart frame differs"
    );
    restart.shutdown_and_wait();
    assert_eq!(
        store(&old).load_local(&id, 1).unwrap().unwrap().bytes,
        bytes
    );
    assert_eq!(fs::read(old.join(ram)).unwrap(), battery);
    assert_eq!(
        fs::read_to_string(local.join(format!("{id}_slot1.meta"))).unwrap(),
        meta
    );
}
