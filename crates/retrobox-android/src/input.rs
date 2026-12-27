//! Libretro P1 masks. Each physical control owns its contribution until release.
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Controls {
    fingers: BTreeMap<i32, u16>,
    devices: BTreeMap<i32, (u16, u16)>,
}

impl Controls {
    pub fn touch(&mut self, id: i32, buttons: Option<u16>) {
        if let Some(mask) = buttons {
            self.fingers.insert(id, mask);
        } else {
            self.fingers.remove(&id);
        }
    }

    pub fn has(&self, id: i32) -> bool {
        self.fingers.contains_key(&id)
    }

    pub fn cancel(&mut self) {
        self.fingers.clear();
    }

    pub fn key(&mut self, device: i32, bit: u16, down: bool) {
        let keys = &mut self.devices.entry(device).or_default().0;
        if down {
            *keys |= bit
        } else {
            *keys &= !bit
        }
    }

    pub fn stick(&mut self, device: i32, x: f32, y: f32) {
        let axes = &mut self.devices.entry(device).or_default().1;
        let axis = |v: f32, negative: u16, positive: u16| {
            let bit = if v < 0.0 { negative } else { positive };
            let threshold = if *axes & bit == 0 { 0.5 } else { 0.35 };
            if v.abs() >= threshold {
                bit
            } else {
                0
            }
        };
        *axes = axis(x, 64, 128) | axis(y, 16, 32);
    }

    pub fn unplug(&mut self, device: i32) {
        self.devices.remove(&device);
    }

    pub fn mask(&self) -> u16 {
        let touch = self.fingers.values().fold(0, |m, b| m | b);
        self.devices.values().fold(touch, |m, (k, a)| m | k | a)
    }
}

// All positions are in Slint logical pixels, relative to the pad surface.
pub fn hit(x: f32, y: f32, width: f32, unit: f32, bottom: f32) -> u16 {
    let dx = (x - 1.5 * unit) / unit;
    let dy = (y - 1.5 * unit) / unit;
    if dx.abs() <= 1.5 && dy.abs() <= 1.5 {
        let h = if dx < -0.42 {
            64
        } else if dx > 0.42 {
            128
        } else {
            0
        };
        let v = if dy < -0.42 {
            16
        } else if dy > 0.42 {
            32
        } else {
            0
        };
        return h | v;
    }
    for (cx, cy, bit) in [
        (width - unit * 0.65, unit * 1.1, 256),
        (width - unit * 2.05, unit * 1.9, 1),
    ] {
        if (x - cx).hypot(y - cy) <= unit * 0.65 {
            return bit;
        }
    }
    if (bottom - 44.0..=bottom).contains(&y) {
        let offset = x - width / 2.0;
        if (6.0..=84.0).contains(&offset.abs()) {
            return if offset < 0.0 { 4 } else { 8 };
        }
    }
    0
}

// Coalesce input between session ticks while preserving taps shorter than a tick.
#[derive(Default)]
pub struct Snapshot {
    held: u16,
    pressed: u16,
    reset: bool,
}

impl Snapshot {
    pub fn update(&mut self, held: u16, reset: bool) {
        if reset {
            self.reset = true;
            self.pressed = 0;
        }
        self.pressed |= held & !self.held;
        self.held = held;
    }
    pub fn take(&mut self) -> (bool, u16, u16) {
        (
            std::mem::take(&mut self.reset),
            std::mem::take(&mut self.pressed),
            self.held,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagonal_and_two_actions_slide_release_and_cancel() {
        let mut c = Controls::default();
        let pad = |x, y| Some(hit(x, y, 600., 50., 210.));
        c.touch(7, pad(135., 10.));
        c.touch(1, pad(567., 55.));
        c.touch(19, pad(498., 95.));
        assert_eq!(c.mask(), 128 | 16 | 256 | 1);
        c.touch(7, pad(300., 40.));
        c.touch(19, None);
        assert!(!c.has(19));
        assert_eq!(c.mask(), 256);
        c.touch(7, pad(566., 55.));
        c.touch(1, None);
        assert_eq!(c.mask(), 256);
        c.cancel();
        assert_eq!(c.mask(), 0);
        assert_eq!(pad(250., 190.), Some(4));
        assert_eq!(pad(350., 190.), Some(8));
    }

    #[test]
    fn sources_release_independently_and_reconnect_neutral() {
        let mut c = Controls::default();
        c.touch(1, Some(256));
        c.key(3, 256, true);
        c.key(4, 1, true);
        c.stick(3, 0.49, -0.8);
        assert_eq!(c.mask(), 273);
        c.cancel();
        c.stick(3, 0.6, -0.4);
        assert_eq!(c.mask(), 401);
        c.key(3, 256, false);
        c.stick(3, 0.3, 0.2);
        assert_eq!(c.mask(), 1);
        c.unplug(4);
        c.key(4, 8, true);
        assert_eq!(c.mask(), 8);
    }

    #[test]
    fn short_tap_is_latched_once_and_pause_discards_pending_input() {
        let mut s = Snapshot::default();
        s.update(8, false);
        s.update(0, false);
        assert_eq!(s.take(), (false, 8, 0));
        assert_eq!(s.take(), (false, 0, 0));
        s.update(1, false);
        s.update(0, true);
        assert_eq!(s.take(), (true, 0, 0));
    }
}
