//! Optional real Slint render path and bounded, same-sequence A/V timing.
use super::*;
use slint::ComponentHandle;
use std::sync::mpsc;

slint::slint! {
    #[edition = "1.19"]
    export component LanPreview inherits Window {
        in property <image> picture;
        in property <int> sequence;
        in property <string> side;
        title: "RetroBox LAN · " + side;
        width: 480px;
        height: 450px;
        background: #101319;
        Image { source: root.picture; image-fit: contain; image-rendering: pixelated; }
    }
}

type Frame = (u64, slint::SharedPixelBuffer<slint::Rgba8Pixel>);

pub(super) struct Preview {
    handle: slint::Weak<LanPreview>,
    pending: Arc<Mutex<Option<Frame>>>,
    rendered: mpsc::Receiver<(u64, Instant)>,
}

pub(super) fn run() -> Result<i32, slint::PlatformError> {
    crate::configure_platform_ui_backend();
    let ui = LanPreview::new()?;
    let host = std::env::args_os().nth(2).is_some_and(|v| v == "host");
    ui.set_side(if host { "Host" } else { "Guest" }.into());
    ui.window().set_position(slint::LogicalPosition::new(
        if host { 30.0 } else { 530.0 },
        80.0,
    ));
    let weak = ui.as_weak();
    let (tx, rendered) = mpsc::sync_channel(128);
    let last = std::cell::Cell::new(0);
    if ui
        .window()
        .set_rendering_notifier(move |state, _| {
            if matches!(state, slint::RenderingState::AfterRendering) {
                if let Some(ui) = weak.upgrade() {
                    let seq = ui.get_sequence();
                    if seq > last.get() {
                        last.set(seq);
                        let _ = tx.try_send((seq as u64, Instant::now()));
                    }
                }
            }
        })
        .is_err()
    {
        eprintln!("render notifications unavailable");
        return Ok(2);
    }
    let preview = Preview {
        handle: ui.as_weak(),
        pending: Default::default(),
        rendered,
    };
    ui.show()?;
    let worker = thread::spawn(move || {
        let code = super::collect(Some(preview));
        let _ = slint::quit_event_loop();
        code
    });
    slint::run_event_loop()?;
    if !worker.is_finished() {
        // A user closing the window should not wait on a pending invite.
        if !ui.window().is_visible() {
            return Ok(1);
        }
    }
    Ok(worker.join().unwrap_or(1))
}

impl Preview {
    pub(super) fn show(&self, seq: u64, bytes: &[u8], w: u32, h: u32) -> Check<()> {
        let buffer = slint::SharedPixelBuffer::clone_from_slice(bytes, w, h);
        if self
            .pending
            .lock()
            .unwrap()
            .replace((seq, buffer))
            .is_some()
        {
            return Ok(());
        }
        let pending = self.pending.clone();
        self.handle
            .upgrade_in_event_loop(move |ui| {
                let frame = pending.lock().unwrap().take();
                if let Some((id, pixels)) = frame {
                    ui.set_picture(slint::Image::from_rgba8(pixels));
                    ui.set_sequence(id as i32);
                }
            })
            .map_err(|_| "preview closed")
    }
}

#[derive(Default)]
struct Batch {
    id: u64,
    queued: Option<Instant>,
    audio: Option<Instant>,
    video: Option<Instant>,
    paired: bool,
}

pub(super) struct Timing {
    batches: [Batch; 128],
    audio: Gaps,
    video: Gaps,
    render_gaps: Gaps,
    last_render: Option<Instant>,
    skew: Gaps,
    video_later: u64,
}

impl Timing {
    pub(super) fn new() -> Self {
        Self {
            batches: std::array::from_fn(|_| Batch::default()),
            audio: Gaps::new(),
            video: Gaps::new(),
            render_gaps: Gaps::new(),
            last_render: None,
            skew: Gaps::new(),
            video_later: 0,
        }
    }

    pub(super) fn enqueue(&mut self, id: u64, queued: Instant) {
        self.batches[id as usize % 128] = Batch {
            id,
            queued: Some(queued),
            ..Default::default()
        };
    }

    fn record(&mut self, seq: u64, at: Instant, is_audio: bool) {
        let batch = &mut self.batches[seq as usize % 128];
        if seq != batch.id {
            return;
        }
        let Some(queued) = batch.queued else { return };
        let (slot, stats) = if is_audio {
            (&mut batch.audio, &mut self.audio)
        } else {
            (&mut batch.video, &mut self.video)
        };
        if slot.is_some() {
            return;
        }
        if !is_audio {
            if let Some(last) = self.last_render.replace(at) {
                self.render_gaps
                    .record(at.saturating_duration_since(last).as_micros() as u64);
            }
        }
        *slot = Some(at);
        stats.record(at.saturating_duration_since(queued).as_micros() as u64);
        if let (Some(a), Some(v)) = (batch.audio, batch.video) {
            if !batch.paired {
                batch.paired = true;
                self.video_later += u64::from(v > a);
                self.skew
                    .record(a.max(v).duration_since(a.min(v)).as_micros() as u64);
            }
        }
    }

    pub(super) fn drain(
        &mut self,
        audio: &AudioOutput,
        preview: Option<&Preview>,
        finish: bool,
        goal: u64,
    ) {
        let start = Instant::now();
        loop {
            while let Some((seq, at)) = audio.take_playout() {
                self.record(seq, at, true);
            }
            if let Some(ui) = preview {
                for (seq, at) in ui.rendered.try_iter() {
                    self.record(seq, at, false);
                }
            }
            let last = &self.batches[goal as usize % 128];
            if !finish
                || start.elapsed() > Duration::from_millis(350)
                || (last.audio.is_some() && (preview.is_none() || last.video.is_some()))
            {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn report(&self, visible: bool) -> Value {
        json!({
            "visible": visible, "played": self.audio.n, "rendered": self.video.n,
            "paired": self.skew.n, "video_later": self.video_later,
            "playout_us": self.audio.summary(), "render_us": self.video.summary(),
            "render_gap_us": self.render_gaps.summary(), "absolute_skew_us": self.skew.summary()
        })
    }
}

#[test]
fn match_only_same_sequence_even_after_wrap() {
    let mut t = Timing::new();
    let now = Instant::now();
    t.enqueue(1, now);
    t.enqueue(129, now);
    t.record(1, now, true);
    t.record(129, now + Duration::from_millis(7), false);
    assert_eq!(t.skew.n, 0);
    t.record(129, now + Duration::from_millis(70), true);
    t.record(129, now, false);
    assert_eq!(
        (t.video.n, t.audio.n, t.skew.n, t.skew.max),
        (1, 1, 1, 63000)
    );
}
