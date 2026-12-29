//! Runs on the single session worker. The simulation thread only copies core data.
use crate::saves::{Store, BATTERY};
use retrobox_domain::save::{hash_bytes, AUTO_SLOT};
use retrobox_emulator::{libretro::LibretroCore, sim_thread::SimThread};
use std::path::{Path, PathBuf};

pub enum Command {
    Save(u32),
    Load(u32),
    Restart,
    CycleDisc,
    Exit,
    ForceExit,
}

pub struct Progress {
    root: PathBuf,
    platform: String,
    hash: String,
    core_id: String,
    store: Store,
    battery: Option<Vec<u8>>,
    supports_savestate: bool,
}

impl Progress {
    pub fn open(
        root: &Path,
        platform: &str,
        hash: &str,
        identity: &str,
        core: &LibretroCore,
        slot: i32,
    ) -> Result<(Self, Option<String>), String> {
        let store = Store::open(root, platform, hash, identity)?;
        let mut warning = None;
        let mut battery = None;
        let mut supports_savestate = unsafe { core.supports_save_state() };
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
            if !supports_savestate && matches!(platform, "gc" | "3ds" | "ps2") {
                // Dolphin/PCSX2 等核心在首次 retro_run 后才会初始化 retro_serialize_size。
                let _ = core.run_frame();
                supports_savestate = core.supports_save_state();
            }
            if supports_savestate {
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
                        let initial = if matches!(platform, "gc" | "3ds" | "ps2") {
                            None
                        } else {
                            core.serialize_state().ok()
                        };
                        if core.unserialize_state(&data).is_err() {
                            if let Some(ref init) = initial {
                                let _ = core.unserialize_state(init);
                            }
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
                    // Never let the first auto-save after a rejected load destroy the only copy.
                    if let Ok(Some(original)) = store.primary(AUTO_SLOT) {
                        store.preserve(AUTO_SLOT, original)?;
                    }
                    warning = Some(
                        if battery.is_some() {
                            "即时档不可用，已读取原生存档"
                        } else {
                            "即时档不兼容或损坏，原件已保留"
                        }
                        .into(),
                    );
                }
            } else if slot >= 0 {
                return Err("该平台核心暂不支持即时存档".into());
            }
        }
        let sram_len = battery.as_ref().map(|b| b.len()).or_else(|| unsafe {
            core.sram_snapshot().map(|s| s.len())
        });
        super::session::write_probe_meta_partial(root, platform, hash, identity, sram_len, None);
        Ok((
            Self {
                root: root.to_path_buf(),
                platform: platform.to_owned(),
                hash: hash.to_owned(),
                core_id: identity.to_owned(),
                store,
                battery,
                supports_savestate,
            },
            warning,
        ))
    }

    pub fn supports_savestate(&self) -> bool {
        self.supports_savestate
    }

    pub fn save(&mut self, sim: &SimThread, slot: u32) -> Result<(), String> {
        if !self.supports_savestate {
            return Err("该平台核心暂不支持即时存档".into());
        }
        let snapshot = sim.checkpoint()?;
        let sram_len = snapshot.sram.as_ref().map(|b| b.len());
        let state_len = Some(snapshot.state.len());
        if let Some(bytes) = snapshot.sram {
            if self.battery.as_ref() != Some(&bytes) {
                self.store.commit(BATTERY, bytes.clone())?;
                println!("RetroBox A4 committed SRAM bytes={}", bytes.len());
                self.battery = Some(bytes);
            }
        }
        let digest = hash_bytes(&snapshot.state);
        self.store.commit(slot, snapshot.state)?;
        super::session::write_probe_meta_partial(
            &self.root,
            &self.platform,
            &self.hash,
            &self.core_id,
            sram_len,
            state_len,
        );
        println!("RetroBox A4 committed slot={slot} {digest}");
        Ok(())
    }

    pub fn execute(&mut self, sim: &SimThread, cmd: Command) -> Result<String, String> {
        match cmd {
            Command::Load(slot) => {
                if !self.supports_savestate {
                    return Err("该平台核心暂不支持即时存档".into());
                }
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
            Command::Restart => {
                sim.restart()?;
                Ok("已重新开始游戏".into())
            }
            Command::CycleDisc => {
                let Some((cur, total)) = sim.disc_status() else {
                    return Err("当前游戏没有可切换的多张光盘".into());
                };
                let next = (cur + 1) % total;
                let (idx, num) = sim.set_disc_index(next)?;
                Ok(format!("已切换到第 {} / {} 张光盘", idx + 1, num))
            }
            Command::Exit => {
                if !self.supports_savestate {
                    return Ok("已退出游戏".into());
                }
                self.save(sim, AUTO_SLOT)?;
                Ok("退出前已保存".into())
            }
            Command::ForceExit => Ok("已强制退出游戏".into()),
        }
    }
}
