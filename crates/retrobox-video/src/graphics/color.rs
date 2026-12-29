//! SDR controls operate on encoded sRGB before the display profile transform.
//! All percentages are relative to neutral. Alpha is never part of the transform.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Color {
    pub saturation: u32,
    pub contrast: u32,
    pub gamma: u32,
}

impl Default for Color {
    fn default() -> Self {
        Self {
            saturation: 100,
            contrast: 100,
            gamma: 100,
        }
    }
}

impl Color {
    pub fn normalized(self) -> Self {
        Self {
            saturation: self.saturation.min(200),
            contrast: self.contrast.min(200),
            gamma: self.gamma.clamp(50, 200),
        }
    }

    pub fn adjust(&mut self, row: i32, delta: i32) {
        let v = match row {
            19 => &mut self.saturation,
            20 => &mut self.contrast,
            21 => &mut self.gamma,
            _ => return,
        };
        *v = v.saturating_add_signed(delta.saturating_mul(5));
        *self = self.normalized();
    }

    pub fn labels(self) -> [String; 3] {
        [
            format!("{}%", self.saturation),
            format!("{}%", self.contrast),
            format!("{:.2}", self.gamma as f32 / 100.),
        ]
    }

    pub fn apply(self, pixels: &mut [u8]) {
        let c = self.normalized();
        if c == Self::default() {
            return;
        }
        let mut curve = [0u8; 256];
        for (i, y) in curve.iter_mut().enumerate() {
            *y = ((i as f32 / 255.).powf(100. / c.gamma as f32) * 255.).round() as u8;
        }
        for p in pixels.chunks_exact_mut(4) {
            let y = (54 * p[0] as i32 + 183 * p[1] as i32 + 19 * p[2] as i32 + 128) >> 8;
            for channel in &mut p[..3] {
                let sat = y * 100 + (*channel as i32 - y) * c.saturation as i32;
                let i = ((sat - 12750) * c.contrast as i32 + 1280000) / 10000;
                *channel = curve[i.clamp(0, 255) as usize];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_profile_and_controls() {
        let mut o: super::super::Options =
            serde_json::from_str(r#"{"enhance":{"sharpness":35}}"#).unwrap();
        assert_eq!(o.enhance.sharpness, 35);
        assert_eq!(o.color, Color::default());
        let mut p = [200, 80, 60, 157, 128, 128, 128, 0];
        let orig = p;
        o.color.apply(&mut p);
        assert_eq!(p, orig);
        o.adjust(19, -30, 1);
        o.color.apply(&mut p);
        assert_eq!(p[0], p[1]);
        assert_eq!(p[0], p[2]);
        assert_eq!(p[3], 157);
        assert_eq!(&p[4..], &orig[4..]);
        o.adjust(20, -20, 1);
        o.adjust(21, 30, 1);
        o.color.apply(&mut p);
        assert_eq!(p, [181, 181, 181, 157, 181, 181, 181, 0]);
        assert_eq!(o.color.gamma, 200);
        assert_eq!(
            serde_json::from_str::<super::super::Options>(&serde_json::to_string(&o).unwrap())
                .unwrap(),
            o
        );
    }
}
