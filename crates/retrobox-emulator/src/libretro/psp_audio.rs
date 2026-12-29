//! Suppress short, one-sided bursts already present in PPSSPP's PCM.
//! Do not compress the mix or change the number of frames.
#[derive(Default, Debug)]
pub(super) struct PspAudio {
    previous: [i32; 2],
    output: [i32; 2],
    remaining: [i32; 2],
}

impl PspAudio {
    pub(super) fn process(&mut self, samples: &mut [i16]) {
        // At 44.1 kHz the filter releases over ~3 ms. Trigger only on a
        // near full-range reversal not shared by the other stereo channel.
        const RELEASE: i32 = 128;
        for pair in samples.chunks_exact_mut(2) {
            let input = [i32::from(pair[0]), i32::from(pair[1])];
            let delta = [
                (input[0] - self.previous[0]).abs(),
                (input[1] - self.previous[1]).abs(),
            ];
            for ch in 0..2 {
                if delta[ch] > 40960 && delta[ch] > 2 * delta[1 - ch] {
                    self.remaining[ch] = RELEASE;
                }
                let mut value = input[ch];
                if self.remaining[ch] > 0 {
                    // One-pole low-pass with a linear return to the dry signal.
                    value += (self.output[ch] - value) * (3 * self.remaining[ch]) / (4 * RELEASE);
                    self.remaining[ch] -= 1;
                }
                self.output[ch] = value;
                pair[ch] = value as i16;
            }
            self.previous = input;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_asymmetric_burst_across_batches_and_releases() {
        let mut audio = PspAudio::default();
        let mut first = [31000, 1400];
        audio.process(&mut first);
        let mut data = [-32000, 1300, 31000, 1200, -31000, 1100];
        audio.process(&mut data);
        let mut prev = first[0] as i32;
        for (i, frame) in data.chunks_exact(2).enumerate() {
            assert!((i32::from(frame[0]) - prev).abs() < 17000);
            assert_eq!(frame[1], 1300 - i as i16 * 100);
            prev = frame[0].into();
        }
        let mut tail = [0; 256];
        audio.process(&mut tail);
        let mut clean = [18000, 4400, -17000, -700];
        let original = clean;
        audio.process(&mut clean);
        assert_eq!(clean, original);
    }

    #[test]
    fn preserves_shared_transients_and_normal_stereo_bit_exactly() {
        let mut samples = [32767, -32768, -32768, 32767, 100, 1500, -2000, 7000];
        let original = samples;
        PspAudio::default().process(&mut samples);
        assert_eq!(samples, original);
    }
}
