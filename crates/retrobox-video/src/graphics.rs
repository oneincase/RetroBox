//! 显示管线核心（UI 无关）：画面配置模型、几何视口计算、滤镜处理任务与
//! GPU/CPU 双路渲染 worker（阶段 D 自 prototype/src/graphics.rs 切分迁入，
//! 代码逐行保留、可见性提升为库 API；Slint 呈现胶水留在应用层）。

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::Arc};

pub mod gpu;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub aspect:u32, pub zoom:u32, pub linear:bool, pub effect:u32, pub strength:u32, pub crop:u32, pub internal:u32,
    // PSP option indices. Old display-v1 profiles inherit PPSSPP defaults.
    pub anisotropy:u32, pub upscale:u32, pub msaa:u32,
}
impl Default for Options {
    fn default()->Self{Self{aspect:0,zoom:0,linear:true,effect:0,strength:50,crop:0,internal:1,anisotropy:4,upscale:0,msaa:0}}
}
impl Options {
    pub fn normalize(mut self,nds:bool)->Self{
        self.aspect=if nds{0}else{self.aspect.min(4)};
        self.zoom=self.zoom.min(7);
        self.effect=self.effect.min(3);
        self.strength=self.strength.min(100);
        self.crop=if nds{0}else{self.crop.min(8)};
        self.internal=self.internal.clamp(1,8);
        self.anisotropy=self.anisotropy.min(4);
        self.upscale=self.upscale.min(4);
        self.msaa=self.msaa.min(3);
        self
    }
    pub fn preset(self)->usize {
        match (self.zoom,self.linear,self.effect){
            (1,false,0)=>0,(0,true,0)=>1,(1,false,1)=>2,(_,_,2)=>3,(_,_,3)=>4,_=>5
        }
    }
    pub fn adjust(&mut self,row:i32,d:i32,internal_count:u32){
        let cycle=|n:u32,count:i32|(n as i32+d).rem_euclid(count) as u32;
        match row {
            1=>{
                let i=cycle(self.preset().min(4) as u32,5);
                self.zoom=if i==1{0}else{1};
                self.linear=i==1||i==3;
                self.effect=i.saturating_sub(1);
                self.strength=if i==3{65}else{50};
            }
            2=>self.aspect=cycle(self.aspect,5),
            3=>self.zoom=cycle(self.zoom,8),
            4=>self.linear=!self.linear,
            5=>self.effect=cycle(self.effect,4),
            6=>self.strength=(self.strength as i32+d*5).clamp(0,100) as u32,
            7=>self.crop=cycle(self.crop/2,5)*2,
            8=>self.internal=cycle(self.internal.saturating_sub(1),internal_count.max(1) as i32)+1,
            13=>self.anisotropy=cycle(self.anisotropy,5),
            14=>self.upscale=cycle(self.upscale,5),
            15=>self.msaa=cycle(self.msaa,4),
            _=>{}
        }
    }
}

/// 各平台默认画质与着色器预设（用户未覆盖时的兜底）——「逐个平台适配」：
/// 掌机给像素清晰 + LCD 网格；经典家用机/街机给 CRT 显像管；3D 主机默认
/// 关闭滤镜并提升内部渲染倍率（核心支持内部分辨率时生效）。
pub fn platform_default(platform:&str)->Options{
    let mut o=Options::default();
    match platform {
        // 掌机像素屏
        "gb" | "gba" | "wonderswan" | "ngp" => { o.aspect=4; o.linear=false; o.zoom=1; o.effect=3; o.strength=55; }
        // 经典家用机 / 街机（横屏默认铺满，竖屏 TATE 保持比例）
        "nes" | "snes" | "megadrive" | "pce" | "sms" | "gg" | "segacd" | "32x"
        | "saturn" | "pcfx" | "atari2600" | "arcade" => { o.aspect=4; o.linear=false; o.effect=2; o.strength=50; }
        // 3D 主机/掌机：无滤镜，内部倍率 2×
        "ps1" | "psp" | "n64" | "dreamcast" | "gc" => { o.aspect=4; o.internal=2; }
        "ps2" | "flash" | "java" => { o.aspect=4; }
        // 双屏掌机默认保持原始比例
        "3ds" | "nds" => {}
        _ => { o.aspect=4; }
    }
    o
}

#[derive(Clone,Default,Serialize,Deserialize)]
pub struct Profiles{ pub entries:BTreeMap<String,Options> }
impl Profiles {
    pub fn effective(&self,scope:&str,platform:&str)->Options{
        [scope,platform,"*"].into_iter().find_map(|key|self.entries.get(key)).copied().unwrap_or_else(||platform_default(platform)).normalize(platform=="nds")
    }
    pub fn write(&self,path:&Path)->std::io::Result<()>{
        let tmp=path.with_extension("json.tmp");
        std::fs::write(&tmp,serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp,path)
    }
}

pub fn viewport(src:[u32;2],area:[u32;2],o:Options,aspect:f32)->[u32;2]{
    let w=src[0].saturating_sub(2*o.crop).max(1) as f32;
    let h=src[1].saturating_sub(2*o.crop).max(1) as f32;
    if o.aspect==3 || (o.aspect==4 && w>h) {
        return [area[0].max(1), area[1].max(1)];
    }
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

#[derive(Clone)]
pub struct Job{ pub data:Arc<Vec<u8>>, pub params:[u32;8], pub generation:u64 }
#[derive(Clone)]
pub struct Output{ pub job:Job, pub pixels:Option<Vec<u8>>, pub gpu:bool }
pub type Picture=(Arc<Vec<u8>>,u32,u32);

/// 内置测试卡（不读 ROM、不联网），供画面设置面板预览。
pub fn test_card()->Picture{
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

/// 启动滤镜处理线程（GPU 优先、CPU 同式回退），返回任务提交端与结果接收端。
/// 线程内不做 UI 等待（UI 线程纪律）；过载由调用方丢弃重发。
pub fn spawn_worker()->(std::sync::mpsc::SyncSender<Job>,std::sync::mpsc::Receiver<Output>){
    let (tx,jobs)=std::sync::mpsc::sync_channel(1);
    let (result,rx)=std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move||gpu::worker(jobs,result));
    (tx,rx)
}

/// 纯 CPU 滤镜渲染（测试与无 GPU 环境校验用；与 display.wgsl 逐项同式）。
pub fn cpu_render(job:&Job)->Option<Vec<u8>>{
    gpu::cpu::render(job)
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
    fn old_psp_profiles_keep_resolution_and_safe_quality_defaults() {
        let mut o: Options = serde_json::from_str(r#"{"internal":8}"#).unwrap();
        assert_eq!((o.internal, o.anisotropy, o.upscale, o.msaa), (8,4,0,0));
        for row in [13,14,15] { o.adjust(row,1,8); }
        assert_eq!((o.anisotropy, o.upscale, o.msaa), (0,1,1));
        assert_eq!(serde_json::from_slice::<Options>(&serde_json::to_vec(&o).unwrap()).unwrap(),o);
    }

    #[test]
    fn profiles_layer_precedence_and_roundtrip() {
        let mut p = Profiles::default();
        p.entries.insert("nes".into(),Options{effect:1,..Default::default()});
        p.entries.insert("game/nes/core/h1".into(),Options{effect:2,strength:70,..Default::default()});
        // 优先级：单游戏 > 平台 > 全局默认
        assert_eq!(p.effective("game/nes/core/h1","nes").effect,2);
        assert_eq!(p.effective("game/nes/core/h2","nes").effect,1);
        // 未覆盖时落平台默认：GB 是 LCD 网格（3），不再一律 Off
        assert_eq!(p.effective("game/nes/core/h2","gb").effect,3);
        // 版本化文件 + 临时文件原子替换 + 回读
        let dir = std::env::temp_dir().join(format!("retrobox-display-test-{}",std::process::id()));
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

    #[test]
    fn platform_default_presets_cover_handheld_console_3d() {
        use super::platform_default;
        let gb = platform_default("gb");
        assert_eq!((gb.aspect, gb.linear, gb.zoom, gb.effect), (4, false, 1, 3));
        let nes = platform_default("nes");
        assert_eq!((nes.aspect, nes.linear, nes.effect), (4, false, 2));
        let ps1 = platform_default("ps1");
        assert_eq!((ps1.aspect, ps1.internal, ps1.effect), (4, 2, 0));
        assert_eq!(platform_default("3ds"), Options::default());
        assert_eq!(platform_default("nds"), Options::default());
        assert_eq!(platform_default("flash").aspect, 4);
        // effective 在无任何覆盖时落平台默认
        let p = Profiles::default();
        assert_eq!(p.effective("game/gb/x/y", "gb").effect, 3);
        assert_eq!(p.effective("game/nes/x/y", "nes").aspect, 4);
    }

    #[test]
    fn viewport_supports_stretch_and_landscape_wide_fill() {
        // aspect = 3: 强制拉伸铺满任何画面
        let stretch = Options { aspect: 3, zoom: 1, ..Default::default() };
        assert_eq!(viewport([256, 240], [1280, 720], stretch, 0.), [1280, 720]);
        assert_eq!(viewport([400, 480], [1280, 720], stretch, 0.), [1280, 720]);
        // aspect = 4 (横屏铺满): 横屏画面铺满，竖屏画面(如竖屏街机/3DS/NDS)保持比例
        let wide_fit = Options { aspect: 4, zoom: 0, ..Default::default() };
        assert_eq!(viewport([256, 240], [1280, 720], wide_fit, 0.), [1280, 720]);
        assert_eq!(viewport([480, 272], [1280, 720], wide_fit, 0.), [1280, 720]);
        // 竖屏街机 240x256 -> 不拉伸，按比例 fit
        assert_eq!(viewport([240, 256], [1280, 720], wide_fit, 0.), [675, 720]);
        // 3DS 400x480 -> w <= h 保持比例不拉伸
        assert_eq!(viewport([400, 480], [1280, 720], wide_fit, 0.), [600, 720]);
        // 开启整数缩放时，竖屏仍按整数倍放大而不拉伸
        let wide_int = Options { aspect: 4, zoom: 1, ..Default::default() };
        assert_eq!(viewport([480, 272], [1280, 720], wide_int, 0.), [1280, 720]);
        assert_eq!(viewport([400, 480], [1280, 720], wide_int, 0.), [400, 480]);
    }
}
