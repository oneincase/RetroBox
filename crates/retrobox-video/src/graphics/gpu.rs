use super::{Job, Output, temporal::{DisplayParams, History}};
use std::sync::mpsc;
use wgpu::*;

struct Buffers {
    size: [u64; 2],
    input: Buffer,
    output: Buffer,
    read: [Buffer; 2],
    read_idx: usize,
    params: Buffer,
    bind: BindGroup,
}

pub(super) struct Renderer {
    device: Device,
    queue: Queue,
    pipeline: ComputePipeline,
    spatial: super::spatial::SpatialPass,
    buffers: Option<Buffers>,
}

impl Renderer {
    fn new() -> Result<Self,String> {
        let adapter = pollster::block_on(Instance::default().request_adapter(&RequestAdapterOptions::default())).ok_or("no GPU")?;
        let (device,queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default(),None)).map_err(|e|e.to_string())?;
        device.push_error_scope(ErrorFilter::Validation);
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("display.wgsl"),
            source: ShaderSource::Wgsl(concat!(include_str!("effects.wgsl"), include_str!("display.wgsl")).into()),
        });
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("RetroBox display"), layout:None, module:&shader,
            entry_point:"main", compilation_options:Default::default(),
        });
        let spatial = super::spatial::SpatialPass::new(&device);
        if let Some(e)=pollster::block_on(device.pop_error_scope()){return Err(e.to_string());}
        Ok(Self{device,queue,pipeline,spatial,buffers:None})
    }
    fn allocate(&self, size:[u64;2]) -> Buffers {
        let make=|size,usage|self.device.create_buffer(&BufferDescriptor{label:None,size,usage,mapped_at_creation:false});
        let input=make(size[0],BufferUsages::STORAGE|BufferUsages::COPY_DST);
        let output=make(size[1],BufferUsages::STORAGE|BufferUsages::COPY_SRC);
        let read=[
            make(size[1],BufferUsages::MAP_READ|BufferUsages::COPY_DST),
            make(size[1],BufferUsages::MAP_READ|BufferUsages::COPY_DST),
        ];
        let params=make(32,BufferUsages::UNIFORM|BufferUsages::COPY_DST);
        let bind=self.device.create_bind_group(&BindGroupDescriptor{
            label:None,layout:&self.pipeline.get_bind_group_layout(0),
            entries:&[
                BindGroupEntry{binding:0,resource:input.as_entire_binding()},
                BindGroupEntry{binding:1,resource:output.as_entire_binding()},
                BindGroupEntry{binding:2,resource:params.as_entire_binding()},
            ],
        });
        Buffers{size,input,output,read,read_idx:0,params,bind}
    }
    #[cfg(test)]
    fn render(&mut self,job:&Job)->Result<Vec<u8>,String>{
        self.render_timed(job, DisplayParams::default())
    }
    fn render_timed(&mut self,job:&Job,time:DisplayParams)->Result<Vec<u8>,String>{
        let [sw,sh,w,h,..]=job.params;
        let size=[sw as u64*sh as u64*4,w as u64*h as u64*4];
        if size.iter().any(|&n|n==0||n>self.device.limits().max_storage_buffer_binding_size as u64) || job.data.len() as u64!=size[0]{return Err("invalid frame size".into());}
        if self.buffers.as_ref().map(|b|b.size)!=Some(size){
            self.spatial.reset_source();
            self.buffers=Some(self.allocate(size));
        }
        let b=self.buffers.as_mut().unwrap();
        let read_idx=b.read_idx & 1;
        b.read_idx=read_idx ^ 1;
        self.queue.write_buffer(&b.input,0,&job.data);
        let mut bytes=[0u8;32];
        for (dst,v) in bytes.chunks_exact_mut(4).zip(job.params) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
        self.queue.write_buffer(&b.params,0,&bytes);
        let mut encoder=self.device.create_command_encoder(&Default::default());
        {
            let mut pass=encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0,&b.bind,&[]);
            pass.dispatch_workgroups(w.div_ceil(8),h.div_ceil(8),1);
        }
        let [_,_,_,_,mode,strength,_,crop] = job.params;
        let vis = [sw,sh].map(|v| v.saturating_sub(2 * crop).max(1));
        let result = self.spatial.encode(&self.device, &self.queue, &mut encoder, &b.output,
            [w,h,mode,strength,vis[0],vis[1],time.step,time.phase],time.regions);
        let read_buf = &b.read[read_idx];
        encoder.copy_buffer_to_buffer(result,0,read_buf,0,size[1]);
        self.queue.submit([encoder.finish()]);
        let slice=read_buf.slice(..);
        let (tx,rx)=mpsc::channel();
        slice.map_async(MapMode::Read,move|r|{let _=tx.send(r);});
        // 仅专用渲染线程等待映射，UI 不等待 GPU。
        self.device.poll(Maintain::Wait);
        rx.recv().map_err(|e|e.to_string())?.map_err(|e|e.to_string())?;
        let result=slice.get_mapped_range().to_vec();
        read_buf.unmap();
        Ok(result)
    }
}

pub(super) fn worker(input:mpsc::Receiver<Job>,out:mpsc::SyncSender<Output>){
    let mut previous = None;
    timed_worker(input.into_iter().map(move |job| {
        let dt = previous.replace((job.params,job.generation)).and_then(|(params,seq)| {
            let n = job.generation.checked_sub(seq)?;
            (params == job.params && n < 16).then(|| 1 + n as u32 * 16_667)
        }).unwrap_or(0);
        let time = DisplayParams { regions: Default::default(), step: dt, phase: job.generation.wrapping_mul(16_667) as u32 };
        (job,time)
    }),out);
}

pub(super) fn timed_worker(input:impl IntoIterator<Item=(Job,DisplayParams)>,out:mpsc::SyncSender<Output>){
    let mut history = History::default();
    let mut gpu=std::panic::catch_unwind(Renderer::new).ok().and_then(|r|r.map_err(|e|eprintln!("Display GPU: {e}")).ok());
    for (job,time) in input {
        if job.data.is_empty() && job.params == [0; 8] {
            if let Some(g) = gpu.as_mut() {
                g.spatial.reset_source();
                g.buffers = None;
            }
            history = History::default();
            continue;
        }
        let mut from_gpu=false;
        let mut pixels = match gpu.as_mut() {
            Some(g) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||g.render_timed(&job,time))).ok().and_then(Result::ok) {
                Some(pixels) => { from_gpu=true; Some(pixels) }
                None => { gpu=None; cpu::render_regions(&job,time.regions) }
            },
            None => cpu::render_regions(&job,time.regions),
        };
        if !from_gpu {
            if let Some(data) = pixels.as_mut() {
                history.apply(data, job.params[2], job.params[4], job.params[5], time);
            }
        }
        if out.send(Output{job,pixels,gpu:from_gpu}).is_err(){break;}
    }
}

/// 纯 CPU 回退路径：与 display.wgsl 逐项同式（最近邻/双线性、裁剪、显示滤镜），
/// 保证 GPU 不可用时观感一致、验收断言两路通用。
pub(crate) mod cpu {
    use super::Job;

    fn smooth(edge0:f32,edge1:f32,x:f32)->f32{
        let t=((x-edge0)/(edge1-edge0)).clamp(0.,1.);
        t*t*(3.-2.*t)
    }

    pub(crate) fn render(job:&Job)->Option<Vec<u8>>{
        render_regions(job, Default::default())
    }
    pub(crate) fn render_regions(job:&Job,regions:super::super::regions::Regions)->Option<Vec<u8>>{
        let [sw,sh,w,h,mode,strength,linear,crop]=job.params;
        if sw==0||sh==0||w==0||h==0||w>4096||h>4096||job.data.len()!=sw as usize*sh as usize*4{return None;}
        let visible=[(sw.saturating_sub(2*crop)).max(1) as f32,(sh.saturating_sub(2*crop)).max(1) as f32];
        let (w,h)=(w as usize,h as usize);
        let data=job.data.as_slice();
        let amount=strength as f32*0.01*smooth(1.,2.,h as f32/visible[1]);
        let linear=linear!=0;
        let at=|px:i32,py:i32,ch:usize|->f32{
            let q=(py.clamp(0,sh as i32-1) as usize*sw as usize+px.clamp(0,sw as i32-1) as usize)*4+ch;
            data[q] as f32/255.
        };
        let mut out=vec![0u8;w*h*4];
        for idy in 0..h{
            for idx in 0..w{
                let uv=[(idx as f32+0.5)/w as f32,(idy as f32+0.5)/h as f32];
                let xy=[uv[0]*visible[0]+crop as f32,uv[1]*visible[1]+crop as f32];
                let mut c=[0f32;3];
                for (ch,cch) in c.iter_mut().enumerate(){
                    *cch=if linear{
                        let base=[(xy[0]-0.5).floor(),(xy[1]-0.5).floor()];
                        let f=[xy[0]-0.5-base[0],xy[1]-0.5-base[1]];
                        let a=at(base[0] as i32,base[1] as i32,ch);
                        let b=at(base[0] as i32+1,base[1] as i32,ch);
                        let e=at(base[0] as i32,base[1] as i32+1,ch);
                        let d=at(base[0] as i32+1,base[1] as i32+1,ch);
                        a*(1.-f[0])*(1.-f[1])+b*f[0]*(1.-f[1])+e*(1.-f[0])*f[1]+d*f[0]*f[1]
                    }else{
                        at(xy[0] as i32,xy[1] as i32,ch)
                    };
                }
                let scale=[w as f32/visible[0],h as f32/visible[1]];
                let fract_xy=[xy[0]-xy[0].floor(),xy[1]-xy[1].floor()];
                if mode==1{
                    let f=1.-amount*smooth(0.48,1.,fract_xy[1]);
                    c.iter_mut().for_each(|v|*v*=f);
                }else if mode==2{
                    // CRT：波束 + 暗角近似（CPU 回退不做桶形失真）+ 孔径格栅
                    let beam=0.5+0.5*(6.2831853*xy[1]).cos();
                    let duv=[uv[0]-0.5,uv[1]-0.5];
                    let corner=duv[0]*duv[0]+duv[1]*duv[1];
                    for (k,v) in c.iter_mut().enumerate(){
                        let mask=0.5+0.5*(2.094395*(idx as f32-k as f32)).cos();
                        *v*=(1.-amount*(0.55*beam+0.45*corner))*(1.-0.20*amount*(1.-mask));
                    }
                }else if mode==3{
                    let edge=[(fract_xy[0]*2.-1.).abs(),(fract_xy[1]*2.-1.).abs()];
                    let f=1.-amount*smooth(0.55,1.,edge[0].max(edge[1]))*smooth(1.5,3.,scale[0].min(scale[1]));
                    c.iter_mut().for_each(|v|*v*=f);
                }else if mode==99{
                    c.iter_mut().for_each(|v|*v=1.-*v);
                }
                let at=(idy*w+idx)*4;
                out[at..at+3].iter_mut().zip(c).for_each(|(o,v)|*o=(v*255.).round() as u8);
                out[at+3]=255;
            }
        }
        if super::super::effects::spatial(mode) {
            super::super::spatial::apply_regions(&mut out, visible.map(|v| v as u32), [w as u32, h as u32], mode, strength,regions);
        }
        if matches!(mode, 4..=7) {
            super::super::effects::apply(&mut out, visible.map(|v| v as u32), [w as u32, h as u32], mode, strength);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::sync::Arc;

    fn frame(w:u32,h:u32)->Arc<Vec<u8>>{
        Arc::new((0..w*h).flat_map(|i|{
            let v=(i%w) as u8*8;
            [v,255-v,(v/2) as u8,255]
        }).collect())
    }

    #[test]
    fn cpu_matches_wgsl_invert_and_identity(){
        // mode 99（GFX-001 反色验收）与 mode 0（无滤镜基线）必须与 GPU 逐字节一致
        let job=Job{data:vec![42,80,160,255,255,255,255,255].into(),params:[2,1,2,1,99,100,0,0],generation:0};
        assert_eq!(cpu::render(&job).unwrap(),vec![213,175,95,255,0,0,0,255]);
        let job=Job{data:vec![42,80,160,255].into(),params:[1,1,1,1,0,100,0,0],generation:0};
        assert_eq!(cpu::render(&job).unwrap(),vec![42,80,160,255]);
    }

    #[test]
    fn cpu_scanline_scales_with_strength_and_fades_below_2x(){
        let plain_in=frame(8,8);
        // 2× 整数、强度 100%：源行块的下半行压暗（fract(xy.y) ≥ 0.48 触发）
        let bright=cpu::render(&Job{data:plain_in.clone(),params:[8,8,16,16,0,0,0,0],generation:0}).unwrap();
        let job=Job{data:plain_in,params:[8,8,16,16,1,100,0,0],generation:0};
        let out=cpu::render(&job).unwrap();
        for y in 0..16usize{
            let row=&out[y*16*4..(y+1)*16*4];
            if y%2==0{
                assert_eq!(&row[16..19],&bright[y*16*4+16..y*16*4+19],"row {y} 未压暗应保持原色");
            }else{
                assert!(row[16]<bright[y*16*4+16],"row {y} 应被压暗（列 4 非黑像素）");
            }
        }
        // 强度 0 与 mode 0 相同
        let zero=cpu::render(&Job{data:frame(8,8),params:[8,8,16,16,1,0,0,0],generation:0}).unwrap();
        assert_eq!(zero,bright);
    }

    #[test]
    fn cpu_crop_shrinks_visible_region(){
        // 4 px 对称裁剪：可见区 24×24，输出 8×8 时等效于源 (4..28) 的最近邻采样
        let job=Job{data:frame(32,32).as_ref().clone().into(),params:[32,32,8,8,0,0,0,4],generation:0};
        let out=cpu::render(&job).unwrap();
        // 输出 (0,0) 对应 uv(0.0625,0.0625) → 源坐标 4+0.0625*24 ≈ 5.5 → 采样 (5,5)
        let q=(5*32+5)*4;
        let src=&frame(32,32)[q..q+3];
        assert_eq!(&out[..3],src);
    }

    #[test]
    fn worker_emits_pixels_via_gpu_or_cpu_fallback(){
        let (tx,jobs)=mpsc::sync_channel(1);
        let (results,rx)=mpsc::sync_channel(1);
        std::thread::spawn(move||worker(jobs,results));
        let params=[16,16,32,32,99,100,0,0];
        tx.send(Job{data:frame(16,16),params,generation:1}).unwrap();
        let out=rx.recv_timeout(std::time::Duration::from_secs(15)).expect("worker output");
        let pixels=out.pixels.expect("回退或 GPU 至少一条路径产出");
        assert_eq!(pixels.len(),32*32*4);
        assert_eq!(pixels[0],255); // frame(16,16) 首像素 [0,255,0] 反色
        assert_eq!(pixels[1],0);
    }

    #[test]
    #[ignore="requires compute-capable GPU"]
    fn gpu_display_effects(){
        let mut gpu=Renderer::new().unwrap();
        let mut job=Job{data:vec![42,80,160,255,255,255,255,255].into(),params:[2,1,8,4,99,100,0,0],generation:0};
        assert_eq!(&gpu.render(&job).unwrap()[..4], &[213,175,95,255]);
        job.params[4]=0;
        let plain=gpu.render(&job).unwrap();
        for n in 1..=10{
            job.params[4]=n;
            let rendered = gpu.render(&job).unwrap();
            assert_ne!(plain,rendered);
            if n >= 4 {
                assert!(rendered.iter().zip(cpu::render(&job).unwrap()).all(|(a,b)| a.abs_diff(b) <= 2));
            }
            job.params[5]=0;
            assert_eq!(plain,gpu.render(&job).unwrap());
            job.params[5]=100;
        }
        job.params[4]=0;
        job.params[6]=1;
        assert_ne!(plain,gpu.render(&job).unwrap());
    }
}
