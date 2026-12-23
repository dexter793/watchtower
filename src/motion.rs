//! Light motion detection on the small stream: average brightness on a coarse grid versus a slow background.
const W: usize = 32;
const H: usize = 18;

#[derive(Default)]
pub struct Detector {
    bg: Vec<f32>,
    streak: u32,
}

impl Detector {
    /// `rgb` is packed RGB. Returns true while something is moving. `sensitivity` runs from 0 to 1.
    pub fn feed(&mut self, rgb: &[u8], w: usize, h: usize, sensitivity: f32) -> bool {
        if w < W * 2 || h < H * 2 || rgb.len() < w * h * 3 {
            return false;
        }
        let mut sum = [0u32; W * H];
        let mut n = [0u32; W * H];
        for y in (0..h).step_by(3) {
            let cy = y * H / h;
            for x in (0..w).step_by(3) {
                let i = (y * w + x) * 3;
                let c = cy * W + x * W / w;
                sum[c] += (rgb[i] as u32 * 3 + rgb[i + 1] as u32 * 6 + rgb[i + 2] as u32) / 10;
                n[c] += 1;
            }
        }
        let cur: Vec<f32> = sum.iter().zip(n).map(|(s, n)| *s as f32 / n.max(1) as f32).collect();
        if self.bg.len() != cur.len() {
            self.bg = cur;
            return false;
        }
        // A light turning on changes everything equally: remove that part.
        let shift = cur.iter().zip(&self.bg).map(|(a, b)| a - b).sum::<f32>() / cur.len() as f32;
        let limit = 22.0 - 14.0 * sensitivity;
        let changed = cur.iter().zip(&self.bg).filter(|(a, b)| (*a - *b - shift).abs() > limit).count();
        for (b, c) in self.bg.iter_mut().zip(&cur) {
            *b += (c - *b) * 0.08;
        }
        let need = (W * H) as f32 * (0.03 - 0.025 * sensitivity);
        self.streak = if changed as f32 >= need.max(2.0) { self.streak + 1 } else { 0 };
        self.streak >= 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(level: u8, block: Option<usize>) -> Vec<u8> {
        let (w, h) = (320, 180);
        let mut v = vec![level; w * h * 3];
        if let Some(x0) = block {
            for y in 60..140 {
                for x in x0..x0 + 50 {
                    v[(y * w + x) * 3..][..3].fill(230);
                }
            }
        }
        v
    }

    #[test]
    fn sees_movement_but_not_light_changes() {
        let mut d = Detector::default();
        for _ in 0..10 {
            assert!(!d.feed(&frame(80, None), 320, 180, 0.5));
        }
        for i in 0..5u8 {
            assert!(!d.feed(&frame(90 + i * 8, None), 320, 180, 0.5), "a light change is not motion");
        }
        let hits = (0..6).filter(|i| d.feed(&frame(120, Some(40 + i * 25)), 320, 180, 0.5)).count();
        assert!(hits >= 4, "{hits}");
    }
}
