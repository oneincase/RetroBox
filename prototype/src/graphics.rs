//! Common display path for local software frames and the NDS worker.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// RGBA → Slint 图像（应用层转换；运行时已改交 `retrobox_video::VideoFrame`，
/// 见 runtime::tick_frame，ARC-003）。
fn image_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    pixels.make_mut_bytes().copy_from_slice(rgba);
    Image::from_rgba8(pixels)
}
use super::*;
use std::{collections::BTreeMap,sync::mpsc};
use serde::{Deserialize,Serialize};
use ui_io::UiIo;
mod gpu;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize,Deserialize)]
#[serde(default)]
struct Options {
    aspect:u32, zoom:u32, linear:bool, effect:u32, strength:u32, crop:u32, internal:u32,
}
impl Default for Options {
    fn default()->Self{Self{aspect:0,zoom:0,linear:true,effect:0,strength:50,crop:0,internal:1}}
}
impl Options {
    fn normalize(mut self,nds:bool)->Self{
        self.aspect=if nds{0}else{self.aspect.min(2)};
        self.zoom=self.zoom.min(7);
        self.effect=self.effect.min(3);
        self.strength=self.strength.min(100);
        self.crop=if nds{0}else{self.crop.min(8)};
        self.internal=self.internal.clamp(1,8);
        self
    }
    fn preset(self)->usize {
        match (self.zoom,self.linear,self.effect){
            (1,false,0)=>0,(0,true,0)=>1,(1,false,1)=>2,(_,_,2)=>3,(_,_,3)=>4,_=>5
        }
    }
    fn adjust(&mut self,row:i32,d:i32,internal_count:u32){
        let cycle=|n:u32,count:i32|(n as i32+d).rem_euclid(count) as u32;
        match row {
            1=>{
                let i=cycle(self.preset().min(4) as u32,5);
                self.zoom=if i==1{0}else{1};
                self.linear=i==1||i==3;
                self.effect=i.saturating_sub(1);
                self.strength=if i==3{65}else{50};
            }
            2=>self.aspect=cycle(self.aspect,3),
            3=>self.zoom=cycle(self.zoom,8),
            4=>self.linear=!self.linear,
            5=>self.effect=cycle(self.effect,4),
            6=>self.strength=(self.strength as i32+d*5).clamp(0,100) as u32,
            7=>self.crop=cycle(self.crop/2,5)*2,
            8=>self.internal=cycle(self.internal.saturating_sub(1),internal_count.max(1) as i32)+1,
            _=>{}
        }
    }
}

#[derive(Clone,Default,Serialize,Deserialize)]
struct Profiles{ entries:BTreeMap<String,Options> }
impl Profiles {
    fn effective(&self,scope:&str,platform:&str)->Options{
        [scope,platform,"*"].into_iter().find_map(|key|self.entries.get(key)).copied().unwrap_or_default().normalize(platform=="nds")
    }
    fn write(&self,path:&Path)->std::io::Result<()>{
        let tmp=path.with_extension("json.tmp");
        std::fs::write(&tmp,serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp,path)
    }
}

fn viewport(src:[u32;2],area:[u32;2],o:Options,aspect:f32)->[u32;2]{
    let w=src[0].saturating_sub(2*o.crop).max(1) as f32;
    let h=src[1].saturating_sub(2*o.crop).max(1) as f32;
    let base=match o.aspect{
        1 if aspect.is_finite() && aspect>0.=>h*aspect,
        2=>h*4./3.,
        _=>w
    };
    let fit=(area[0] as f32/base).min(area[1] as f32/h);
    let scale=match o.zoom{
        0=>fit,_ if fit<1.=>fit,1=>fit.floor(),n=>fit.floor().min((n-1) as f32)
    };
    [(base*scale).round().max(1.) as u32,(h*scale).round().max(1.) as u32]
}

struct Job{ data:Arc<Vec<u8>>,params:[u32;8],generation:u64 }
struct Output{ job:Job,pixels:Option<Vec<u8>>,gpu:bool }
type Picture=(Arc<Vec<u8>>,u32,u32);

pub struct Display {
    tx:mpsc::SyncSender<Job>,rx:mpsc::Receiver<Output>,
    profiles:Profiles, draft:Profiles, scope:String,
    current:String,last:Option<Picture>, sample:Picture,
    params:[u32;8],generation:u64,dirty:bool,fallback:bool,
    path:PathBuf, io:Option<UiIo>,
    /// 已应用的最大结果代（丢弃过期帧）；processed 为最近一次处理输出。
    applied:u64, processed:Option<(Arc<Vec<u8>>,[u32;2],bool)>,
    shown_original:bool, repaint:bool, hint:bool,
    last_area:[u32;2], lang:bool, dirty_labels:bool,
}

fn test_card()->Picture{
    // A stepped mountain skyline, water reflections and pixel-width test stripes.
    let mut p=Vec::new();
    for y in 0i32..144 {
        for x in 0i32..192 {
            let horizon=92;
            let mut c=if y<horizon{[32+y,44+y/3,104+y/2]}else{[17,47,91]};
            if (x-121).pow(2)+(y-59).pow(2)<31*31 && (y<60||y%5!=0){ c=[255,224-y,112]; }
            for (a,b) in [(23,43),(78,71),(168,49)]{
                if y<horizon && y>b+(x-a).abs()*2/3{c=[28,29,72];}
            }
            if y>=horizon && y%4==0{
                c=if (x-121+(y*23%17)-8).abs()<30-(y-horizon)/3{[247,140,117]}else{[58,118,165]};
            }
            if y>128 && x>11 && x<180 {
                let n=(x-12)/28;
                c=if x%2==0 || y<136 {[[235,74,105],[246,152,73],[255,225,142],[75,216,174],[76,172,255],[185,135,243]][n as usize]}else{[18,26,59]};
            }
            p.extend([c[0] as u8,c[1] as u8,c[2] as u8,255]);
        }
    }
    (Arc::new(p),192,144)
}

fn game_key(rt:&Runtime)->String{
    format!("game/{}/{}/{}",rt.platform,rt.identity().as_deref().unwrap_or(""),rt.active_game_id.as_deref().unwrap_or(""))
}

impl Display{
    fn new()->Self{
        let (tx,jobs)=mpsc::sync_channel(1);
        let (result,rx)=mpsc::sync_channel(1);
        std::thread::spawn(move||gpu::worker(jobs,result));
        Self{tx,rx,profiles:Profiles::default(),draft:Profiles::default(),scope:"*".into(),current:String::new(),last:None,sample:test_card(),params:[0;8],generation:0,dirty:true,fallback:false,path:PathBuf::new(),io:None,applied:0,processed:None,shown_original:false,repaint:true,hint:false,last_area:[0,0],lang:false,dirty_labels:true}
    }
    fn platform<'a>(&'a self,rt:&'a Runtime)->&'a str{
        if self.scope.starts_with("game/"){&rt.platform}else{&self.scope}
    }
    fn labels(&self,ui:&AppWindow,rt:&Runtime){
        let en=ui.get_is_english();
        let p=self.platform(rt);
        let o=self.draft.effective(&self.scope,p).normalize(p=="nds");
        let scope=if self.scope=="*"{if en{"Global".to_owned()}else{"全局默认".to_owned()}}else if self.scope.starts_with("game/"){if en{"This game".to_owned()}else{"当前游戏".to_owned()}}else{platforms::display_for(p)};
        let presets=if en{["Pixel","Soft","Arcade","CRT","LCD","Custom"]}else{["清晰像素","柔和平滑","街机扫描线","CRT 显像管","LCD 网格","自定义"]};
        let ratio=if en{["Original","Core","4:3"]}else{["原始比例","核心推荐","4:3"]};
        let effects=if en{["Off","Scanlines","CRT","LCD"]}else{["关闭","扫描线","CRT 显像管","LCD 网格"]};
        let internal = crate::libretro::internal_resolution_capability(p).map(|cap| {
            let index = o.internal.saturating_sub(1) as usize % cap.labels.len();
            cap.labels[index].to_owned()
        });
        let values:Vec<String>=vec![scope.into(),presets[o.preset()].into(),ratio[o.aspect as usize].into(),
            match o.zoom{0=>if en{"Fit"}else{"适应窗口"}.into(),1=>if en{"Integer"}else{"自动整数"}.into(),n=>format!("{}×",n-1)},
            match (o.linear,en){(true,true)=>"Bilinear",(true,false)=>"双线性",(false,true)=>"Nearest",_=>"最近邻"}.into(),
            effects[o.effect as usize].into(),format!("{}%",o.strength),
            if p=="nds"{if en{"Locked"}else{"双屏锁定"}.into()}else{format!("{} px",o.crop)},
            if let Some(label) = internal {
                format!("{} · {}", label, if en{"core"}else{"核心"})
            } else if en { "Unsupported by core".to_owned() } else { "核心未提供".to_owned() },
            match (self.draft.entries.contains_key(&self.scope),en){(true,true)=>"Reset",(true,false)=>"重置此层",(false,true)=>"Default",_=>"已继承默认"}.into()];
        ui.set_gfx_values(Rc::new(VecModel::from(values.into_iter().map(SharedString::from).collect::<Vec<_>>())).into());
    }
    fn edit(&mut self,ui:&AppWindow,rt:&Runtime,row:i32,d:i32){
        match row {
            10=>{self.draft=self.profiles.clone();self.scope=if rt.has_game(){game_key(rt)}else{"*".into()};}
            0=>{
                let mut scopes=vec!["*".to_owned()];
                if rt.has_game(){scopes.extend([rt.platform.clone(),game_key(rt)]);}
                else{scopes.extend(PROFILES.iter().map(|p|p.id.to_owned()));}
                let i=scopes.iter().position(|p|p==&self.scope).unwrap_or_default();
                self.scope=scopes[(i as i32+d).rem_euclid(scopes.len() as i32) as usize].clone();
            }
            9=>{self.draft.entries.remove(&self.scope);}
            1..=8=>{
                let p=self.platform(rt).to_owned();
                if p=="nds" && matches!(row,2|7){return;}
                if row == 8 && crate::libretro::internal_resolution_option(&p).is_none() { return; }
                let mut o=self.draft.effective(&self.scope,&p);
                let internal_count = crate::libretro::internal_resolution_capability(&p)
                    .map(|cap| cap.values.len() as u32).unwrap_or(1);
                o.adjust(row,d,internal_count);
                self.draft.entries.insert(self.scope.clone(),o);
                if row == 8 {
                    let _ = crate::libretro::set_internal_resolution(&p, o.internal);
                }
            }
            _=>{}
        }
        ui.set_gfx_original(false);
        self.labels(ui,rt);
        self.dirty=true;
    }

    /// 渲染用的作用域：有游戏时固定为当前游戏键，避免上一次编辑残留的作用域
    /// 把 A 游戏的覆盖层套到 B 游戏上。
    fn render_scope(&self,rt:&Runtime)->String{
        if rt.has_game(){game_key(rt)}else{"*".to_owned()}
    }

    /// 把一帧（原始缓冲或处理结果）发布到界面：图像 + 目标尺寸 + 采样模式。
    fn show(&self,ui:&AppWindow,rgba:&[u8],bw:u32,bh:u32,dw:u32,dh:u32,linear:bool){
        ui.set_game_frame(image_from_rgba(bw,bh,rgba));
        ui.set_display_w(dw as f32);
        ui.set_display_h(dh as f32);
        ui.set_gfx_nearest(!linear);
    }

    /// 计算几何并发送处理任务；无滤镜且 1:1 时直接走零处理基线路径。
    fn send(&mut self,ui:&AppWindow,rt:&Runtime){
        let Some((data,w,h)) = self.last.clone() else { return };
        let nds = rt.platform == "nds";
        let scope = self.render_scope(rt);
        let o = self.draft.effective(&scope,self.platform(rt)).normalize(nds);
        let area = [(ui.get_canvas_w().max(1.)) as u32,(ui.get_canvas_h().max(1.)) as u32];
        let dst = viewport([w,h],area,o,rt.display_aspect);
        // 固定倍率放不下时提示实际倍率（计划 §1）；scale 按高度折算，与 viewport 同式
        let visible_h = h.saturating_sub(2*o.crop).max(1) as f32;
        self.hint = o.zoom >= 2 && dst[1] as f32 / visible_h < (o.zoom - 1) as f32 - 0.001;
        self.params = [w,h,dst[0],dst[1],o.effect,o.strength,o.linear as u32,o.crop];
        if o.effect==0 && o.crop==0 && dst==[w,h] {
            // 无滤镜基线：跳过处理线程，源帧直接交由 Slint 缩放
            self.applied = self.generation;
            self.processed = Some((data,[w,h],o.linear));
            self.repaint = true;
            return;
        }
        self.generation += 1;
        let job = Job{data,params:self.params,generation:self.generation};
        if self.tx.try_send(job).is_err() {
            // 处理线程忙：保留 dirty，下一帧重发（过载丢帧，符合计划 §4.1.4）
            self.dirty = true;
            self.generation -= 1;
        }
    }

    /// 顶部信息行：核心输出尺寸、实际显示倍率、内部倍率与降级提示。
    fn refresh_info(&mut self,ui:&AppWindow){
        let [w,h,_,dh,effect,_,_,_] = self.params;
        if w == 0 { return; }
        let en = ui.get_is_english();
        let mult = dh as f32 / h.max(1) as f32;
        let mult_s = if (mult - mult.round()).abs() < 0.05 {
            format!("{}×",mult.round() as i32)
        } else {
            format!("{mult:.2}×")
        };
        let hint = if self.hint {
            if en {" · scaled to fit"} else {" · 空间不足按适配显示"}
        } else { "" };
        let back = if self.fallback && effect >= 2 {
            if en {" · CPU fallback approximates CRT/LCD"} else {" · CPU 回退近似 CRT/LCD"}
        } else { "" };
        let info = if en {
            format!("Source {w}×{h} · Display {mult_s} · Internal 1×{hint}{back}")
        } else {
            format!("源 {w}×{h} · 显示 {mult_s} · 内部 1×{hint}{back}")
        };
        if ui.get_gfx_info().as_str() != info { ui.set_gfx_info(info.into()); }
    }

    /// 每个计时器 tick（UI 线程）调用：取走新帧、轮询处理结果、刷新界面属性。
    /// 只做属性写入与队列出队，处理在线程完成（UI 线程纪律）。
    pub fn update(&mut self,ui:&AppWindow,rt:&mut Runtime){
        if let Some((rgba,w,h)) = rt.pending_picture.take() {
            let key = game_key(rt);
            if self.current != key {
                // 换游戏：上一游戏未取回的处理结果全部作废
                self.current = key;
                self.applied = 0;
                while self.rx.try_recv().is_ok() {}
            }
            self.last = Some((Arc::new(rgba),w,h));
            self.dirty = true;
        }
        let lang = ui.get_is_english();
        if self.lang != lang {
            self.lang = lang;
            self.dirty_labels = true;
        }
        let area = [(ui.get_canvas_w().max(1.)) as u32,(ui.get_canvas_h().max(1.)) as u32];
        if area != self.last_area {
            self.last_area = area;
            self.dirty = true;
        }
        while let Ok(out) = self.rx.try_recv() {
            self.fallback = !out.gpu;
            if out.job.generation >= self.applied && out.pixels.is_some() {
                self.applied = out.job.generation;
                let [_,_,dw,dh,_,_,linear,_] = out.job.params;
                self.processed = Some((Arc::new(out.pixels.unwrap()),[dw,dh],linear != 0));
                self.repaint = true;
            }
        }
        if self.dirty { self.dirty = false; self.send(ui,rt); }
        if ui.get_gfx_open() && self.dirty_labels {
            self.dirty_labels = false;
            self.labels(ui,rt);
        }
        self.refresh_info(ui);
        let want_original = ui.get_gfx_original();
        if want_original != self.shown_original {
            self.shown_original = want_original;
            self.repaint = true;
        }
        if self.repaint {
            self.repaint = false;
            if want_original {
                // 按住 X 查看原图：源缓冲按同一目标矩形显示
                if let Some((data,w,h)) = &self.last {
                    let [_,_,dw,dh,_,_,linear,_] = self.params;
                    self.show(ui,data,*w,*h,dw,dh,linear != 0);
                }
            } else if let Some((pixels,dst,linear)) = &self.processed {
                self.show(ui,pixels,dst[0],dst[1],dst[0],dst[1],*linear);
            }
        }
    }

    /// A 应用：草稿提交为本层覆盖并异步落盘（失败保留内存值并提示重试）。
    fn apply(&mut self,ui:&AppWindow){
        self.profiles = self.draft.clone();
        let (profiles,path) = (self.profiles.clone(),self.path.clone());
        if let Some(io) = &self.io {
            io.run(
                move || profiles.write(&path).is_ok(),
                move |ui,_,saved| if !saved {
                    show_load_error(ui,if ui.get_is_english() {
                        "Display settings write failed. Apply again."
                    } else {
                        "画面配置写入失败，请重新应用"
                    });
                },
            );
        }
        ui.set_gfx_open(false);
        ui.set_gfx_original(false);
        self.dirty = true;
        self.dirty_labels = true;
    }

    /// B 取消：草稿回滚到已提交配置并关闭面板。
    fn cancel(&mut self,ui:&AppWindow){
        self.draft = self.profiles.clone();
        ui.set_gfx_open(false);
        ui.set_gfx_original(false);
        self.dirty = true;
    }
}

/// 构建画面管线：读取本机配置（损坏时回退默认值）、注册面板回调。
pub fn bind(ui:&AppWindow,io:&UiIo,runtime:Rc<RefCell<Runtime>>,path:PathBuf)->Rc<RefCell<Display>>{
    let mut display = Display::new();
    display.path = path.clone();
    display.io = Some(io.clone());
    match std::fs::read(&path).map_err(|e| e.to_string())
        .and_then(|bytes| serde_json::from_slice::<Profiles>(&bytes).map_err(|e| e.to_string()))
    {
        Ok(profiles) => display.profiles = profiles,
        Err(error) => eprintln!("RetroBox display config unavailable, defaults in use: {error}"),
    }
    display.draft = display.profiles.clone();
    let display = Rc::new(RefCell::new(display));
    let ui_handle = ui.as_weak();
    ui.on_graphics({
        let (display,rt) = (display.clone(),runtime.clone());
        move |row,d| {
            let Some(ui) = ui_handle.upgrade() else { return };
            let mut gfx = display.borrow_mut();
            match row {
                11 => gfx.apply(&ui),
                12 => gfx.cancel(&ui),
                10 => {
                    // 首次打开且尚无画面时用内置测试卡预览（不读 ROM、不联网）
                    if gfx.last.is_none() { gfx.last = Some(gfx.sample.clone()); }
                    gfx.edit(&ui,&rt.borrow(),row,d);
                }
                _ => gfx.edit(&ui,&rt.borrow(),row,d),
            }
            gfx.repaint = true;
        }
    });
    display
}

#[cfg(test)]
pub(crate) fn render_for_test(data:Arc<Vec<u8>>,params:[u32;8])->Option<Vec<u8>>{
    gpu::cpu::render(&Job{data,params,generation:1})
}

#[cfg(test)]
pub(crate) fn job_for_test(data:Arc<Vec<u8>>,params:[u32;8])->Job{
    Job{data,params,generation:1}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_matches_plan_geometry_cases() {
        // 计划 §1 示例：256×384 的 NDS 双屏帧在 1100×850 可用区域内，自动整数 = 2× → 512×768
        assert_eq!(viewport([256,384],[1100,850],Options{zoom:1,..Default::default()},0.),[512,768]);
        // 适应窗口（默认）：256×240 → 1000×620 内容区
        assert_eq!(viewport([256,240],[1000,620],Options::default(),0.),[661,620]);
        // 竖屏街机（已转正 240×256）：按高度适配
        assert_eq!(viewport([240,256],[1000,620],Options::default(),0.),[581,620]);
        // 固定 3×（zoom=4）放不下：临时降到 2×，保留偏好
        assert_eq!(viewport([256,240],[1000,620],Options{zoom:4,..Default::default()},0.),[512,480]);
        // 固定 1×（zoom=2）
        assert_eq!(viewport([256,240],[1000,620],Options{zoom:2,..Default::default()},0.),[256,240]);
        // 空间不足：自动整数改用等比缩小（计划 §4.2）
        assert_eq!(viewport([256,240],[100,620],Options{zoom:1,..Default::default()},0.),[100,94]);
        // 4:3 校正：非方形像素，按高度整数对齐
        assert_eq!(viewport([256,240],[1000,620],Options{aspect:2,..Default::default()},0.),[827,620]);
        // 核心推荐：aspect 由核心报告（含旋转取倒数），这里 1.5
        assert_eq!(viewport([256,240],[1000,620],Options{aspect:1,..Default::default()},1.5),[930,620]);
        // 裁剪缩小可见区域后仍按可用区适配
        assert_eq!(viewport([256,240],[1000,620],Options{crop:4,..Default::default()},0.),[663,620]);
        // 1920×1080 与 Retina 2×（逻辑像素换算后）常规档位不越界
        for area in [[1280,720],[1920,1080],[2560,1350]] {
            for zoom in 0..8u32 {
                let [w,h] = viewport([256,240],area,Options{zoom,..Default::default()},0.);
                assert!(w <= area[0] && h <= area[1], "zoom {zoom} 在 {area:?} 越界 {w}×{h}");
                assert!(w >= 1 && h >= 1);
            }
        }
    }

    #[test]
    fn options_lock_nds_and_cycle_rows() {
        // NDS 双屏锁定：原始比例 + 不裁剪（保证下屏触摸映射精确到一个原生像素）
        let o = Options{aspect:2,crop:8,..Default::default()}.normalize(true);
        assert_eq!((o.aspect,o.crop),(0,0));
        assert_eq!(Options{effect:9,strength:255,zoom:99,..Default::default()}.normalize(false).strength,100);
        let mut o = Options::default();
        o.adjust(3,-1,8); // 倍率循环（0=适应 → 7）
        assert_eq!(o.zoom,7);
        o.adjust(3,1,8);
        assert_eq!(o.zoom,0);
        o.adjust(2,1,8);
        assert_eq!(o.aspect,1);
        o.adjust(4,1,8);
        assert!(!o.linear); // 默认双线性（柔和平滑基线），切换后为最近邻
        o.adjust(6,-2,8);
        assert_eq!(o.strength,40);
        // 预设轮转：默认（柔和平滑）→ 下一档街机扫描线（强度 50）
        let mut o = Options::default();
        assert_eq!(o.preset(),1);
        o.adjust(1,1,8);
        assert_eq!((o.zoom,o.linear,o.effect,o.strength),(1,false,1,50));
    }

    #[test]
    fn profiles_layer_precedence_and_roundtrip() {
        let mut p = Profiles::default();
        p.entries.insert("nes".into(),Options{effect:1,..Default::default()});
        p.entries.insert("game/nes/core/h1".into(),Options{effect:2,strength:70,..Default::default()});
        // 优先级：单游戏 > 平台 > 全局默认
        assert_eq!(p.effective("game/nes/core/h1","nes").effect,2);
        assert_eq!(p.effective("game/nes/core/h2","nes").effect,1);
        assert_eq!(p.effective("game/nes/core/h2","gb").effect,0);
        // 版本化文件 + 临时文件原子替换 + 回读
        let dir = env::temp_dir().join(format!("retrobox-display-test-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-v1.json");
        p.write(&path).unwrap();
        let loaded:Profiles = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(loaded.entries.len(),2);
        assert_eq!(loaded.effective("game/nes/core/h1","nes").strength,70);
        // 损坏配置必须可被识别（bind 层回退默认值，不崩溃）
        std::fs::write(&path,b"{broken").unwrap();
        assert!(serde_json::from_slice::<Profiles>(&std::fs::read(&path).unwrap()).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
