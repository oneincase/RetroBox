//! Runs on the single session worker. The simulation thread only copies core data.
use crate::saves::{Store, BATTERY};
use retrobox_domain::save::{hash_bytes, AUTO_SLOT};
use retrobox_emulator::{libretro::LibretroCore, sim_thread::SimThread};
use std::path::Path;

pub enum Command {
    Save(u32),
    Load(u32),
    Exit,
}

pub struct Progress {
    store: Store,
    battery: Option<Vec<u8>>,
}

impl Progress {
    pub fn open(
        root: &Path,
        hash: &str,
        identity: &str,
        core: &LibretroCore,
        slot: i32,
    ) -> Result<(Self, Option<String>), String> {
        let store = Store::open(root, hash, identity)?;
        let mut warning = None;
        let mut battery = None;
        // The core has loaded the ROM but ownership has not yet moved to SimThread.
        unsafe {
            match store.load(BATTERY) {
                Ok(Some(bytes))
                    if core.sram_snapshot().is_some_and(|s| s.len() == bytes.len())
                        && core.restore_sram(&bytes) =>
                {
                    println!("RetroBox A4 restored SRAM bytes={}", bytes.len());
                    battery = Some(bytes);
                }
                Ok(None) => {}
                _ => warning = Some("原生存档异常，原件已保留".into()),
            }
            let auto = if (0..=9).contains(&slot) {
                Ok(Some(store.load(slot as u32)?.ok_or("该手动槽位没有存档")?))
            } else if slot == -2 {
                Ok(None)
            } else if battery.is_some() && store.prefer_battery().unwrap_or(false) {
                println!("RetroBox A5 starting with synced SRAM");
                Ok(None)
            } else {
                store.load(AUTO_SLOT)
            };
            let loaded = auto.and_then(|state| {
                if let Some(data) = state {
                    let initial = core.serialize_state()?;
                    if initial.len() != data.len() {
                        return Err("长度不匹配".into());
                    }
                    if core.unserialize_state(&data).is_err() {
                        core.unserialize_state(&initial)?;
                        return Err("核心拒绝".into());
                    }
                    if slot >= 0 {
                        println!("RetroBox A4 restored slot={slot} {}", hash_bytes(&data));
                    } else {
                        println!("RetroBox A4 restored auto {}", hash_bytes(&data));
                    }
                }
                Ok(())
            });
            if slot >= 0 && loaded.is_err() {
                return Err("指定存档与核心不兼容".into());
            }
            if loaded.is_err() {
                warning = Some(
                    if battery.is_some() {
                        "即时档不可用，已读取原生存档"
                    } else {
                        "即时档不兼容或损坏，原件已保留"
                    }
                    .into(),
                );
            }
        }
        Ok((Self { store, battery }, warning))
    }

    pub fn save(&mut self, sim: &SimThread, slot: u32) -> Result<(), String> {
        let snapshot = sim.checkpoint()?;
        if let Some(bytes) = snapshot.sram {
            if self.battery.as_ref() != Some(&bytes) {
                self.store.commit(BATTERY, bytes.clone())?;
                println!("RetroBox A4 committed SRAM bytes={}", bytes.len());
                self.battery = Some(bytes);
            }
        }
        let digest = hash_bytes(&snapshot.state);
        self.store.commit(slot, snapshot.state)?;
        println!("RetroBox A4 committed slot={slot} {digest}");
        Ok(())
    }

    pub fn execute(&mut self, sim: &SimThread, cmd: Command) -> Result<String, String> {
        match cmd {
            Command::Load(slot) => {
                let data = self.store.load(slot)?.ok_or("该槽位暂无存档")?;
                let digest = hash_bytes(&data);
                sim.restore_checkpoint(data)?;
                println!("RetroBox A4 restored slot={slot} {digest}");
                Ok(format!("已读入槽位 {slot}，继续后生效"))
            }
            Command::Save(slot) => {
                self.save(sim, slot)?;
                Ok(format!("已保存到槽位 {slot}"))
            }
            Command::Exit => {
                self.save(sim, AUTO_SLOT)?;
                Ok("退出前已保存".into())
            }
        }
    }
}
