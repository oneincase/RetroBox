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
        ConflictChoice, SyncEngine, SyncStatus, WebDavProvider,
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
        let s = engine.sync(&id, slot, None).unwrap();
        if s == SyncStatus::Conflict {
            assert_eq!(
                engine
                    .sync(&id, slot, Some(ConflictChoice::UseRemote))
                    .unwrap(),
                SyncStatus::Synced
            )
        } else {
            assert_eq!(s, SyncStatus::Synced)
        }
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
        assert_eq!(state.core_id, core.identity);
        core.unserialize_state(&state.bytes).unwrap();
        assert!(core.run_frame().0.is_some());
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
        println!("A5 desktop restored state and SRAM");
    }
}
