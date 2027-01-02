//! Where every icon goes, and how things move. No Windows code here.

use std::f32::consts::{FRAC_PI_2, PI};

#[derive(Clone, Copy, Default, Debug)]
pub struct Spring {
    pub x: f32,
    v: f32,
}

impl Spring {
    pub fn at(x: f32) -> Self {
        Spring { x, v: 0.0 }
    }

    /// Critically damped: gets there as fast as it can without bouncing. `speed` in radians a second.
    pub fn step(&mut self, to: f32, speed: f32, dt: f32) {
        // exact solution, so a long frame after a stutter cannot blow it up
        let (d, decay) = (self.x - to, (-speed * dt).exp());
        let k = (self.v + speed * d) * dt;
        self.x = to + (d + k) * decay;
        self.v = (self.v - speed * k) * decay;
        if (self.x - to).abs() < 0.001 && self.v.abs() < 0.02 {
            *self = Spring::at(to);
        }
    }

    pub fn still(&self, to: f32) -> bool {
        self.x == to
    }
}

/// How much an icon grows when its centre is `distance` from the mouse.
pub fn magnification(distance: f32, reach: f32, most: f32) -> f32 {
    let d = distance.abs() / reach;
    if d >= 1.0 {
        return 1.0;
    }
    1.0 + (most - 1.0) * (d * FRAC_PI_2).cos().powi(2)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub left: f32,
    pub width: f32,
    pub scale: f32,
}

pub struct Magnify {
    /// Where the mouse is, in the same units as the widths.
    pub mouse: f32,
    pub reach: f32,
    pub most: f32,
    /// 0 flat, 1 fully magnified.
    pub amount: f32,
}

/// Lays items of `widths` (with `gap` between them) centred on `middle`. With magnification, items near the
/// mouse grow and push the others away, while the point under the mouse stays where it was.
pub fn layout(widths: &[f32], gap: f32, middle: f32, magnify: &Magnify, out: &mut Vec<Slot>) {
    out.clear();
    if widths.is_empty() {
        return;
    }
    let total = widths.iter().sum::<f32>() + gap * (widths.len() - 1) as f32;
    let start = middle - total / 2.0;
    let mouse = magnify.mouse.clamp(start, start + total);
    let (mut rest, mut grown, mut under) = (start, start, start);
    for &width in widths {
        let full = magnification(rest + width / 2.0 - magnify.mouse, magnify.reach, magnify.most);
        let scale = 1.0 + (full - 1.0) * magnify.amount;
        let slot = Slot { left: grown, width: width * scale, scale };
        // the item (with the gap after it) under the mouse, and the same spot once grown
        if mouse >= rest && mouse <= rest + width + gap {
            under = slot.left + (mouse - rest) / (width + gap) * (slot.width + gap);
        }
        out.push(slot);
        rest += width + gap;
        grown += slot.width + gap;
    }
    let shift = mouse - under;
    out.iter_mut().for_each(|s| s.left += shift);
}

/// How high (0 to 1) a launching icon is, `t` seconds after the click: a few jumps, then it waits still
/// for its window.
pub fn bounce(t: f32) -> f32 {
    const EACH: f32 = 0.62;
    const JUMPS: f32 = 3.0;
    if t >= EACH * JUMPS {
        return 0.0;
    }
    (t / EACH * PI).sin().abs()
}

/// How high (0 to 1) an icon jumps to say "got it", `t` seconds after the click.
pub fn hop(t: f32) -> f32 {
    const UP: f32 = 0.34;
    if t < UP { (t / UP * PI).sin() } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn magnify(mouse: f32, amount: f32) -> Magnify {
        Magnify { mouse, reach: 150.0, most: 1.7, amount }
    }

    #[test]
    fn flat_layout_is_centred_and_evenly_spaced() {
        let mut slots = vec![];
        layout(&[50.0; 4], 10.0, 500.0, &magnify(500.0, 0.0), &mut slots);
        assert_eq!(slots.iter().map(|s| s.left).collect::<Vec<_>>(), [385.0, 445.0, 505.0, 565.0]);
    }

    #[test]
    fn magnified_items_never_overlap_and_the_spot_under_the_mouse_stays() {
        let widths = [52.0, 52.0, 12.0, 52.0, 52.0, 52.0, 52.0];
        let mut slots = vec![];
        for step in 0..=200 {
            let mouse = 300.0 + step as f32 * 2.0;
            layout(&widths, 8.0, 500.0, &magnify(mouse, 1.0), &mut slots);
            for pair in slots.windows(2) {
                assert!((pair[1].left - pair[0].left - pair[0].width - 8.0).abs() < 0.01, "at {mouse}");
            }
            let mut flat = vec![];
            layout(&widths, 8.0, 500.0, &magnify(mouse, 0.0), &mut flat);
            if let Some(i) = flat.iter().position(|s| mouse >= s.left && mouse <= s.left + s.width) {
                let part = (mouse - flat[i].left) / (flat[i].width + 8.0);
                let now = slots[i].left + part * (slots[i].width + 8.0);
                assert!((now - mouse).abs() < 0.01, "at {mouse}: {now}");
            }
        }
    }

    #[test]
    fn moving_the_mouse_never_makes_the_dock_jump() {
        let widths = [52.0; 9];
        let (mut a, mut b) = (vec![], vec![]);
        for step in 0..3000 {
            let mouse = 200.0 + step as f32 * 0.25;
            layout(&widths, 8.0, 500.0, &magnify(mouse, 1.0), &mut a);
            layout(&widths, 8.0, 500.0, &magnify(mouse + 0.25, 1.0), &mut b);
            assert!(a.iter().zip(&b).all(|(a, b)| (a.left - b.left).abs() < 2.0), "jump at {mouse}");
        }
    }

    #[test]
    fn click_hop_is_a_single_small_bounce() {
        assert_eq!(hop(0.0), 0.0);
        assert!(hop(0.17) > 0.9, "up near the middle");
        assert_eq!(hop(0.5), 0.0, "back down and done");
    }

    #[test]
    fn launch_bounce_stops_after_a_few_jumps() {
        assert!(bounce(0.1) > 0.0 && bounce(1.0) > 0.0, "still jumping early on");
        assert_eq!(bounce(10.0), 0.0, "done bouncing, waits still");
    }

    #[test]
    fn a_spring_arrives_without_overshoot_even_after_a_long_stutter() {
        for dt in [1.0 / 240.0, 1.0 / 60.0, 0.5] {
            let mut s = Spring::default();
            for _ in 0..2000 {
                s.step(1.0, 18.0, dt);
                assert!((0.0..=1.0001).contains(&s.x), "{} at {dt}", s.x);
            }
            assert!(s.still(1.0));
        }
    }
}
