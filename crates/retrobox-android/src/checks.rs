//! Debug instrumentation only. The test APK supplies a private, temporary loopback CA.
use jni::{
    objects::{JClass, JObject, JString},
    JNIEnv,
};
use retrobox_platform::credentials::{default_store, CredentialStore};
use retrobox_sync::{
    pairing,
    sync::{ConflictChoice, WebDavProvider},
};
use std::{fs, path::Path, time::Duration};

fn metadata(root: &Path, endpoint: &str, ok: bool) -> Result<(), String> {
    use retrobox_library::{catalog::GameEntry, metadata::MetadataClient};
    if !endpoint.starts_with("http://127.0.0.1:") {
        return Err("loopback".into());
    }
    let cache = tempfile::tempdir_in(root).map_err(|_| "temp")?;
    let make = || {
        MetadataClient::new(endpoint).map(|c| {
            c.with_cache(cache.path(), Duration::from_secs(600))
                .with_bearer_token("fixture")
        })
    };
    let entry = GameEntry {
        id: "android-test".into(),
        title: "Local".into(),
        platform: "nes".into(),
        path: "test.nes".into(),
        sha256: "test".into(),
        size: 1,
        modified_at: 0,
        cover_path: None,
        favorite: false,
        last_played_at: 0,
    };
    let r = make()?.lookup(&entry);
    if ok {
        if r?.and_then(|v| v.title).as_deref() != Some("Cached")
            || make()?.lookup(&entry)?.and_then(|v| v.title).as_deref() != Some("Cached")
        {
            return Err("cache".into());
        }
    } else if !r.is_err_and(|e| e.contains("401"))
        || cache.path().join("metadata-android-test.json").exists()
    {
        return Err("401".into());
    }
    Ok(())
}

struct TestKeys<'a>(&'a dyn CredentialStore);
impl CredentialStore for TestKeys<'_> {
    fn get(&self, k: &str) -> Result<Option<String>, String> {
        self.0.get(&format!("a5-fixture-{k}"))
    }
    fn set(&self, k: &str, v: &str) -> Result<(), String> {
        self.0.set(&format!("a5-fixture-{k}"), v)
    }
    fn delete(&self, k: &str) -> Result<(), String> {
        self.0.delete(&format!("a5-fixture-{k}"))
    }
}
fn advance(dir: &Path, hash: &str) -> Result<(), String> {
    use retrobox_emulator::libretro::{set_save_directory, set_system_directory, LibretroCore};
    let rom = crate::library::rom(dir, hash);
    if retrobox_domain::save::hash_file(&rom).map_err(|_| "rom")? != hash {
        return Err("hash".into());
    }
    set_system_directory(dir)?;
    set_save_directory(dir)?;
    unsafe {
        let mut core = LibretroCore::load(
            "libfceumm_libretro.so",
            retrobox_domain::platform::profile_for("nes").unwrap(),
        )?;
        core.load_rom(rom)?;
        let local = crate::saves::Store::open(dir, "nes", hash, &core.identity)?;
        let battery = local
            .primary(crate::saves::BATTERY)?
            .ok_or("missing SRAM")?;
        if !core.restore_sram(&battery) || core.sram_snapshot().as_ref() != Some(&battery) {
            return Err("SRAM".into());
        }
        let state = local.primary(0)?.ok_or("missing state")?;
        core.unserialize_state(&state)?;
        let mut frames = 0;
        for i in 0..420 {
            core.set_input(if (45..55).contains(&i) {
                8
            } else if i > 90 && i % 25 < 5 {
                256
            } else {
                0
            });
            if core.run_frame().0.is_some() {
                frames += 1
            }
        }
        let next = core.serialize_state()?;
        let ram = core.sram_snapshot().ok_or("battery")?;
        if frames == 0 || state == next || battery == ram {
            return Err(format!(
                "progress frames={frames} SRAM changed={}",
                battery != ram
            ));
        }
        local.commit(0, next)?;
        local.commit(crate::saves::BATTERY, ram)?;
    }
    Ok(())
}

fn run(store: &dyn CredentialStore, root: &Path, op: &str, arg: &str) -> Result<(), String> {
    const PROBE: &str = "a5-restart";
    match op {
        "401" | "cache" => return metadata(root, arg, op == "cache"),
        "write" => return store.set(PROBE, "persist"),
        "read" => {
            if store.get(PROBE)?.as_deref() != Some("persist") {
                return Err("restart".into());
            }
            return store.delete(PROBE);
        }
        "missing" => {
            return if store.get(PROBE)?.is_none() {
                Ok(())
            } else {
                Err("not removed".into())
            }
        }
        "failed-write" => {
            return if store.set(PROBE, "replace").is_err() {
                Ok(())
            } else {
                Err("write".into())
            }
        }
        "failed-read" => {
            return if store.get(PROBE).is_err() {
                Ok(())
            } else {
                Err("read".into())
            }
        }
        "join" => return pairing::join("127.0.0.1", arg, &TestKeys(store)).map_err(String::from),
        "remove" => {
            pairing::unpair(&TestKeys(store))?;
            return if TestKeys(store).get(pairing::KEY)?.is_none() {
                Ok(())
            } else {
                Err("paired".into())
            };
        }
        _ => {}
    }
    let dir = root.join("a5-fixture");
    let hash = fs::read_to_string(dir.join("hash")).map_err(|_| "hash")?;
    if op == "advance" {
        return advance(&dir, hash.trim());
    }
    let ca = fs::read(dir.join("ca.pem")).map_err(|_| "CA")?;
    let key = TestKeys(store).get(pairing::KEY)?.ok_or("unpaired")?;
    let dav = WebDavProvider::loopback_fixture(&dir, 38472, &ca, key).map_err(|_| "client")?;
    let slot = arg.parse().map_err(|_| "slot")?;
    let mut conflict = false;
    let result = super::cloud::sync_slot(&dir, dav, "nes", hash.trim(), slot, || {
        conflict = true;
        match op {
            "remote" => Ok(ConflictChoice::UseRemote),
            "local" => Ok(ConflictChoice::KeepLocal),
            _ => Err("cancelled".into()),
        }
    });
    match op {
        "reject" if result.as_ref().is_err_and(|e| e.contains("未授权")) && !conflict => Ok(()),
        "offline" if result.as_ref().is_err_and(|e| e.contains("连接失败")) && !conflict => {
            Ok(())
        }
        "cancel" if conflict && result.is_err() => Ok(()),
        "sync" if !conflict && result.is_ok() => Ok(()),
        "remote" | "local" if conflict && result.is_ok() => Ok(()),
        _ => Err(result.err().unwrap_or("unexpected result".into())),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_CloudInstrumentedTest_check(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    context: JObject<'_>,
    root: JString<'_>,
    op: JString<'_>,
    arg: JString<'_>,
) -> jni::sys::jboolean {
    let Ok(store) = default_store(&mut env, &context) else {
        return 0;
    };
    let mut text = |j: &JString| env.get_string(j).map(String::from).unwrap_or_default();
    let (root, op, arg) = (text(&root), text(&op), text(&arg));
    match run(&store, Path::new(&root), &op, &arg) {
        Ok(()) => 1,
        Err(e) => {
            let _ = env.throw_new(
                "java/lang/IllegalStateException",
                format!("A5 check {op} failed: {e}"),
            );
            0
        }
    }
}
