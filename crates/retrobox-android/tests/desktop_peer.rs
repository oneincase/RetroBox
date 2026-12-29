#![cfg(debug_assertions)]
//! Isolated desktop peer for platforms/android/roundtrip.py.
use retrobox_domain::{
    credentials::CredentialStore,
    platform::profile_for,
    save::{hash_file, SaveArtifact},
};
use retrobox_emulator::libretro::{set_save_directory, set_system_directory, LibretroCore};
use retrobox_sync::{
    pairing,
    sync::{
        battery::{nes_id, BATTERY_SLOT},
        SyncEngine, SyncStatus, WebDavProvider,
    },
};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::Mutex,
};

#[derive(Default)]
struct Ephemeral(Mutex<Option<String>>);
impl CredentialStore for Ephemeral {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&self, _: &str, value: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(value.into());
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        self.0.lock().unwrap().take();
        Ok(())
    }
}

#[test]
#[ignore = "requires the isolated ARM64 emulator and a local battery-backed game"]
fn desktop_peer() {
    let dir = PathBuf::from(env::var_os("RB_A5_DIR").unwrap());
    let rom = PathBuf::from(env::var_os("RB_A5_ROM").unwrap());
    let id = nes_id(&hash_file(&rom).unwrap()).unwrap();
    let store = Ephemeral::default();
    let invite = pairing::Invitation::loopback_fixture().unwrap();
    // The harness reads a private pipe. Never put the invitation into test output.
    let mut fifo = fs::OpenOptions::new()
        .write(true)
        .open(dir.join("invite"))
        .unwrap();
    fifo.write_all(invite.code.as_bytes()).unwrap();
    drop(fifo);
    invite.serve(&store).unwrap();
    let dav = WebDavProvider::loopback_fixture(
        &dir,
        38472,
        &fs::read(dir.join("ca.pem")).unwrap(),
        store.get(pairing::KEY).unwrap().unwrap(),
    )
    .unwrap()
    .with_nes_battery(dir.join("sram"));
    let engine = SyncEngine::new(dav);
    set_system_directory(&dir).unwrap();
    set_save_directory(&dir).unwrap();
    let profile = profile_for("nes").unwrap();
    let load = |var| unsafe {
        let mut core = LibretroCore::load(env::var_os(var).unwrap(), profile).unwrap();
        core.load_rom(&rom).unwrap();
        core
    };
    let sync = |slot| {
        assert_eq!(engine.sync_latest(&id, slot).unwrap(), SyncStatus::Synced);
    };
    unsafe {
        let core = load("RB_A5_CORE");
        for _ in 0..120 {
            core.run_frame();
        }
        let data = core.serialize_state().unwrap();
        engine
            .save_local(&SaveArtifact::new(
                &id,
                "nes",
                &core.identity,
                0,
                data.clone(),
            ))
            .unwrap();
        sync(0);
        drop(core);
        let desktop = load("RB_A5_DESKTOP");
        for _ in 0..60 {
            desktop.run_frame();
        }
        let ram = desktop.sram_snapshot().unwrap();
        fs::create_dir_all(dir.join("sram")).unwrap();
        fs::write(dir.join(format!("sram/{id}.srm")), &ram).unwrap();
        sync(BATTERY_SLOT);
        drop(desktop);
        println!("A5 seeded");
        io::stdout().flush().unwrap();
        assert_eq!(io::stdin().lock().lines().next().unwrap().unwrap(), "pull");
        sync(0);
        let state = engine.load_local(&id, 0).unwrap().unwrap();
        assert_ne!(state.bytes, data);
        let core = load("RB_A5_CORE");
        assert!(retrobox_domain::save::matches_save_core(
            0,
            &state.core_id,
            &core.identity
        ));
        eprintln!(
            "A5 builds: macOS {} / Android {}",
            core.identity, state.core_id
        );
        core.unserialize_state(&state.bytes).unwrap();
        assert!(core.run_frame().0.is_some());
        for _ in 0..90 {
            core.run_frame();
        }
        let resumed = core.serialize_state().unwrap();
        assert_ne!(resumed, state.bytes);
        let resumed_ram = core.sram_snapshot().unwrap();
        let next = SaveArtifact::new(&id, "nes", &core.identity, 0, resumed);
        drop(core);
        sync(BATTERY_SLOT);
        let restored = fs::read(dir.join(format!("sram/{id}.srm"))).unwrap();
        assert_ne!(
            ram, restored,
            "use a game that writes battery RAM after Start"
        );
        let desktop = load("RB_A5_DESKTOP");
        assert!(desktop.restore_sram(&restored));
        assert_eq!(desktop.sram_snapshot().unwrap(), restored);
        assert!(desktop.run_frame().0.is_some());
        drop(desktop);
        engine.save_local(&next).unwrap();
        sync(0);
        if resumed_ram != restored {
            fs::write(dir.join(format!("sram/{id}.srm")), resumed_ram).unwrap();
        }
        sync(BATTERY_SLOT);
        // Verify the published payload from an empty data root, independent of both caches.
        let clean = dir.join("clean");
        let fresh = SyncEngine::new(
            WebDavProvider::loopback_fixture(
                &clean,
                38472,
                &fs::read(dir.join("ca.pem")).unwrap(),
                store.get(pairing::KEY).unwrap().unwrap(),
            )
            .unwrap()
            .with_nes_battery(clean.join("sram")),
        );
        for slot in [0, BATTERY_SLOT] {
            assert!(fresh.load_local(&id, slot).unwrap().is_none());
            assert_eq!(fresh.sync_latest(&id, slot).unwrap(), SyncStatus::Synced);
            let downloaded = fresh.load_local(&id, slot).unwrap().unwrap();
            let expected = engine.load_local(&id, slot).unwrap().unwrap();
            assert_eq!(downloaded.bytes, expected.bytes);
            assert_eq!(downloaded.updated_at, expected.updated_at);
            let core = load("RB_A5_CORE");
            if slot == BATTERY_SLOT {
                assert!(core.restore_sram(&downloaded.bytes));
            } else {
                core.unserialize_state(&downloaded.bytes).unwrap();
            }
            assert!(core.run_frame().0.is_some());
        }
        eprintln!("A5 cold download: state and SRAM restored from empty directory");
        println!("A5 desktop restored state and SRAM");
    }
}
