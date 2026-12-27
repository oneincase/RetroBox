//! One serial worker for provider reads, filesystem changes and startup recovery.
use super::{session::Host, GameRow, StartupWindow};
use crate::library::{self, Game};
use jni::{
    objects::{JByteArray, JObject, JString, JValue},
    JNIEnv,
};
use slint::{ComponentHandle, Model, VecModel, Weak};
use std::{
    io::{self, Read},
    sync::{atomic::Ordering, mpsc, Arc, OnceLock},
};

pub enum Command {
    Scan,
    Preferences([u8; 4]),
    Search(String),
    Rename(usize, String, String),
    Inspect(String),
    Cloud(Option<(String, String)>),
    Favorite(usize, String, bool),
    Cover(usize, String),
    Import,
    Remove(usize, String),
    Erase(String),
}
type Job = (Arc<Host>, Weak<StartupWindow>, Command);
static QUEUE: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();

pub fn submit(host: &Arc<Host>, w: &StartupWindow, cmd: Command) {
    let preferences = matches!(cmd, Command::Preferences(_));
    if !preferences && (w.get_busy() || w.get_running()) {
        return;
    }
    let tx = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Job>(2);
        std::thread::Builder::new()
            .name("nes-library".into())
            .spawn(move || {
                for (host, ui, cmd) in rx {
                    if let Command::Preferences(values) = cmd {
                        if library::save_preferences(&host.root, values).is_err() {
                            let _ =
                                ui.upgrade_in_event_loop(|w| w.set_status("设置保存失败".into()));
                        }
                        continue;
                    }
                    if host.destroyed.load(Ordering::Acquire) {
                        continue;
                    }
                    let inspect = match &cmd {
                        Command::Inspect(h) | Command::Cloud(Some((h, _))) => Some(h.clone()),
                        _ => None,
                    };
                    let result = match cmd {
                        Command::Preferences(_) => unreachable!(),
                        Command::Search(query) => {
                            Ok(match super::cloud::prompt(&host, "search", &query) {
                                Ok(fields) => Change::Search(fields[0].trim().to_owned()),
                                Err(_) => Change::Report(String::new()),
                            })
                        }
                        Command::Rename(i, hash, title) => {
                            match super::cloud::prompt(&host, "rename", &title) {
                                Ok(fields) => library::rename(&host.root, &hash, &fields[0])
                                    .map(|t| Change::Renamed(i, t)),
                                Err(_) => Ok(Change::Report(String::new())),
                            }
                        }
                        Command::Inspect(_) => Ok(Change::Report(String::new())),
                        Command::Scan => library::scan(&host.root)
                            .map(|entries| {
                                Change::Initial(
                                    library::preferences(&host.root),
                                    entries
                                        .into_iter()
                                        .map(|g| {
                                            let cover = library::cover(&host.root, &g.hash)
                                                .map(cover_pixels);
                                            (g, cover)
                                        })
                                        .collect(),
                                )
                            })
                            .map_err(|_| "无法读取游戏库".to_string()),
                        Command::Cloud(target) => {
                            super::cloud::run(&host, target).map(Change::Report)
                        }
                        Command::Import => pick(&host, None),
                        Command::Favorite(i, h, v) => library::favorite(&host.root, &h, v)
                            .map(|_| Change::Favorite(i, v))
                            .map_err(|_| "收藏更新失败".into()),
                        Command::Cover(i, h) => pick(&host, Some((i, h))),
                        Command::Erase(hash) => crate::saves::erase(&host.root, &hash)
                            .map(|_| Change::Message("已清除存档，游戏仍在库中")),
                        Command::Remove(index, hash) => library::remove(&host.root, &hash)
                            .map(|_| Change::Removed(index))
                            .map_err(|_| "移除失败，请重试".to_string()),
                    };
                    if !host.destroyed.load(Ordering::Acquire) {
                        let slots = inspect.map(|h| {
                            let dir = host.root.join("saves/nes").join(h);
                            (0..10)
                                .map(|i| {
                                    let p = dir.join(format!("slot-{i}"));
                                    p.is_file() || p.with_extension("prev").is_file()
                                })
                                .collect::<Vec<_>>()
                        });
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            if let Some(s) = slots {
                                w.set_slots(std::rc::Rc::new(VecModel::from(s)).into());
                            }
                            apply(&w, result)
                        });
                    }
                }
            })
            .expect("library worker");
        tx
    });
    if preferences {
        if tx.try_send((host.clone(), w.as_weak(), cmd)).is_err() {
            w.set_status("设置未保存，请稍后重试".into());
        }
        return;
    }
    host.cancel.store(false, Ordering::Release);
    let cloud = matches!(cmd, Command::Cloud(_));
    w.set_importing(matches!(cmd, Command::Import));
    if tx.try_send((host.clone(), w.as_weak(), cmd)).is_ok() {
        w.set_busy(true);
        w.set_status(
            if cloud {
                "正在处理同步…"
            } else if w.get_importing() {
                "正在导入…"
            } else {
                "正在更新游戏库…"
            }
            .into(),
        );
    } else {
        w.set_importing(false);
        w.set_status("游戏库正在忙，请稍后重试".into());
    }
}

type Pixels = slint::SharedPixelBuffer<slint::Rgb8Pixel>;
fn cover_pixels(bytes: Vec<u8>) -> Pixels {
    Pixels::clone_from_slice(&bytes, library::COVER_W, library::COVER_H)
}
enum Change {
    Favorite(usize, bool),
    Cover(usize, Pixels),
    Report(String),
    Search(String),
    Renamed(usize, String),
    Initial([u8; 4], Vec<(Game, Option<Pixels>)>),
    Added(Game),
    Removed(usize),
    Message(&'static str),
}

fn row(g: Game) -> GameRow {
    GameRow {
        key: g.title.to_lowercase().into(),
        last: format!("{:039}", g.played).into(),
        title: g.title.into(),
        favorite: g.favorite,
        cover: Default::default(),
        detail: format!(
            "NES   ·   {} KiB   ·   {}",
            g.bytes.div_ceil(1024),
            &g.hash[..8]
        )
        .into(),
        hash: g.hash.into(),
        played: g.played > 0,
    }
}

fn apply(w: &StartupWindow, change: Result<Change, String>) {
    let games = w.get_games();
    let model = games.as_any().downcast_ref::<VecModel<GameRow>>().unwrap();
    let msg: String = match change {
        Ok(Change::Search(query)) => {
            if w.get_tab() == 0 {
                w.set_tab(1);
            }
            w.set_query(query.into());
            String::new()
        }
        Ok(Change::Renamed(i, title)) => {
            if let Some(mut g) = model.row_data(i) {
                g.key = title.to_lowercase().into();
                g.title = title.into();
                model.set_row_data(i, g);
            }
            "游戏已改名".into()
        }
        Ok(Change::Initial([a, b, c, d], entries)) => {
            w.set_size_index(a.into());
            w.set_position_index(b.into());
            w.set_opacity_index(c.into());
            w.set_recent(d != 0);
            let rows = entries
                .into_iter()
                .map(|(g, p)| {
                    let mut r = row(g);
                    if let Some(p) = p {
                        r.cover = slint::Image::from_rgb8(p);
                    }
                    r
                })
                .collect::<Vec<_>>();
            model.set_vec(rows);
            String::new()
        }
        Ok(Change::Favorite(i, v)) => {
            if let Some(mut g) = model.row_data(i) {
                g.favorite = v;
                model.set_row_data(i, g);
            }
            if v {
                "已加入收藏"
            } else {
                "已取消收藏"
            }
            .into()
        }
        Ok(Change::Cover(i, p)) => {
            if let Some(mut g) = model.row_data(i) {
                g.cover = slint::Image::from_rgb8(p);
                model.set_row_data(i, g);
            }
            "已更换封面".into()
        }
        Ok(Change::Added(game)) => {
            model.push(row(game));
            "已导入本地副本".into()
        }
        Ok(Change::Removed(index)) => {
            // While busy, neither playback nor another mutation can reorder rows.
            model.remove(index);
            "已移除副本，保留存档".into()
        }
        Ok(Change::Report(s)) => s,
        Ok(Change::Message(s)) => s.into(),
        Err(s) => s,
    };
    println!("RetroBox A2 library={} {msg}", model.row_count());
    w.set_status(msg.into());
    w.set_busy(false);
    w.set_importing(false);
}

pub fn played(w: &StartupWindow, index: usize) {
    let games = w.get_games();
    let model = games.as_any().downcast_ref::<VecModel<GameRow>>().unwrap();
    if let Some(mut game) = model.row_data(index) {
        game.played = true;
        game.last = format!(
            "{:039}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        )
        .into();
        if index == 0 {
            model.set_row_data(0, game);
        } else {
            model.remove(index);
            model.insert(0, game);
        }
    }
}

struct Document<'a, 'j> {
    env: &'a mut JNIEnv<'j>,
    activity: &'a JObject<'static>,
    buffer: JByteArray<'j>,
}

impl Read for Document<'_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self
            .env
            .call_method(
                self.activity,
                "readNes",
                "([BI)I",
                &[
                    JValue::Object(&self.buffer),
                    JValue::Int(bytes.len().min(65536) as i32),
                ],
            )
            .and_then(|v| v.i())
            .map_err(io::Error::other)?;
        if n == -1 {
            return Ok(0);
        }
        if n <= 0 || n as usize > bytes.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // JNI jbyte and u8 have the same size and alignment.
        let signed =
            unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<i8>(), n as usize) };
        self.env
            .get_byte_array_region(&self.buffer, 0, signed)
            .map_err(io::Error::other)?;
        Ok(n as usize)
    }
}

fn pick(host: &Host, cover: Option<(usize, String)>) -> Result<Change, String> {
    let mut env = host.vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = host.activity.as_obj();
    let result = (|| {
        let name = env
            .call_method(
                activity,
                "pickNes",
                "(Z)Ljava/lang/String;",
                &[JValue::Bool(cover.is_some() as u8)],
            )
            .and_then(|v| v.l())
            .map_err(|_| "无法打开文件，请检查读取权限")?;
        if name.is_null() {
            return Ok(Change::Message("已取消导入"));
        }
        let name = JString::from(name);
        let name = String::from(env.get_string(&name).map_err(|_| "无法读取文件名")?);
        let buffer = env
            .new_byte_array(65536)
            .map_err(|_| "无法创建文件缓冲区")?;
        let stream = Document {
            env: &mut env,
            activity,
            buffer,
        };
        if let Some((index, hash)) = cover {
            return library::set_cover(&host.root, &hash, stream)
                .map(|pixels| Change::Cover(index, cover_pixels(pixels)));
        }
        let (game, added) = library::import(&host.root, &name, stream, || {
            host.cancel.load(Ordering::Acquire) || host.destroyed.load(Ordering::Acquire)
        })?;
        Ok(if added {
            Change::Added(game)
        } else {
            Change::Message("游戏已在库中，未重复导入")
        })
    })();
    let _ = env.exception_clear();
    let _ = env.call_method(activity, "closeNes", "()V", &[]);
    let _ = env.exception_clear();
    result
}
