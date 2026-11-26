//! The little clock under the corner map (#68): a round face with an hour and a minute
//! hand, and under it a strip of sky with the sun crossing it by day and the moon by
//! night, where the sky the world is drawn under has them.
//!
//! A face with hands is read at a glance, by the shape the hands make, where words ("half
//! past four") have to be read; and it is small and round, as the map's marks are. A
//! twelve-hour face cannot tell four in the morning from four in the afternoon, but the
//! strip under it does: the sun is up or it is not.

use glam::{Vec2, Vec3};

use super::gpu::{self, Instance};
use crate::env::Environment;

/// Where the sun and moon are, as the renderer has them (`Environment::sun_pos` and
/// `sun_dir`), for the strip.
#[derive(Clone, Copy, Debug)]
pub struct Sky {
    /// Toward the sun, even at night.
    pub sun: Vec3,
    /// Toward the moon: the light at night, opposite the sun.
    pub moon: Vec3,
    /// How much the moon is out, 0 by day to 1 once the dusk has gone.
    pub night: f32,
}

impl Sky {
    pub fn of(env: &Environment) -> Self {
        let sun = env.sun_pos;
        // The sky draws the moon at the light by night (`sun_dir`), and the renderer's
        // moon is put opposite the sun as below whenever it is not the light.
        let moon = if env.daylight { Vec3::new(-sun.x, (-sun.y).max(0.15), -sun.z).normalize() } else { env.sun_dir };
        Self { sun, moon, night: smoothstep(-0.06, -0.2, sun.y) }
    }
}

impl Default for Sky {
    fn default() -> Self {
        Self::of(&Environment::at(12.0, 0.3))
    }
}

/// Where the horizon lies in the strip, from -1 at its top to 1 at its foot (as
/// minimap.wgsl's `HORIZON`).
const HORIZON: f32 = 0.35;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Day, dusk and night, weighed as `Environment::at` weighs its sky, from the sine of the
/// sun's height.
fn weights(elev: f32) -> (f32, f32, f32) {
    let day = smoothstep(-0.02, 0.35, elev);
    let night = smoothstep(0.05, -0.22, elev);
    (day, (1.0 - day - night).max(0.0), night)
}

fn blend(w: (f32, f32, f32), day: [f32; 3], dusk: [f32; 3], night: [f32; 3]) -> [f32; 3] {
    [0usize, 1, 2].map(|i| day[i] * w.0 + dusk[i] * w.1 + night[i] * w.2)
}

/// The clock and the strip, laid under a map whose foot is at `foot` (its middle and the
/// y of its lower edge), `s` the scale of sizes. Returns the strip's middle and half its
/// size, which the shader keeps the sun, the moon and the hills within.
pub fn draw(foot: Vec2, s: f32, hour: f32, sky: &Sky, out: &mut Vec<Instance>) -> [f32; 4] {
    let r = 15.0 * s;
    let centre = Vec2::new(foot.x, foot.y + 9.0 * s + r);
    let mut face = Instance::new(gpu::FACE | gpu::FREE, centre.into(), r * 1.3, [0.10, 0.125, 0.16, 0.92]);
    face.size = [r * 1.3; 2];
    out.push(face);
    // The hands, from a little behind the middle: the hour's short, warm and thick, the
    // minute's long and pale.
    let h = hour.rem_euclid(24.0);
    let turn = |a: f32| Vec2::new(a.sin(), -a.cos());
    for (angle, long, thick, color) in [
        ((h % 12.0) / 12.0 * std::f32::consts::TAU, 0.50, 0.10, [0.93, 0.84, 0.59, 1.0]),
        (h.fract() * std::f32::consts::TAU, 0.74, 0.065, [0.95, 0.935, 0.89, 1.0]),
    ] {
        let (dir, tail) = (turn(angle), 0.14 * r);
        let length = long * r;
        let mut hand = Instance::new(gpu::HAND | gpu::FREE, (centre + dir * (length - tail) * 0.5).into(), 0.0, color);
        hand.size = [(length + tail) * 0.5, thick * r];
        hand.dir = dir.into();
        out.push(hand);
    }
    out.push(Instance::new(gpu::CIRCLE | gpu::FREE, centre.into(), 0.13 * r, [0.93, 0.84, 0.59, 1.0]));

    // The strip of sky, as if looking south: the sun comes up on the left (east) and goes
    // down on the right, as the hands go round.
    let half = Vec2::new(52.0 * s, 15.0 * s);
    let middle = Vec2::new(foot.x, centre.y + r + 8.0 * s + half.y);
    let strip = [middle.x, middle.y, half.x, half.y];
    let w = weights(sky.sun.y);
    let air = blend(w, [0.46, 0.69, 0.90], [0.56, 0.47, 0.66], [0.07, 0.10, 0.21]);
    let mut back = Instance::new(gpu::SKY | gpu::FREE, middle.into(), 0.0, [air[0], air[1], air[2], 0.95]);
    back.size = (half + Vec2::splat(8.0 * s)).into();
    out.push(back);
    let horizon = middle.y + half.y * HORIZON;
    let rise = half.y * (1.0 + HORIZON);
    let body = 4.2 * s;
    let at = |d: Vec3| Vec2::new(middle.x - d.x / 0.9 * (half.x - body - 3.0 * s), horizon - d.y * (rise - body - 2.0 * s));
    let mut sky_mark = |kind: u32, p: Vec2, size: f32, color: [f32; 4]| out.push(Instance::new(kind | gpu::IN_SKY, p.into(), size, color));
    // The stars come out as the dusk goes.
    if sky.night > 0.0 {
        for (x, y) in [(-0.62, -0.55), (-0.28, -0.12), (0.08, -0.62), (0.36, -0.28), (0.71, -0.58), (-0.85, -0.05)] {
            sky_mark(gpu::GLOW, middle + Vec2::new(x, y) * half, 2.2 * s, [0.95, 0.96, 1.0, 0.85 * sky.night]);
        }
    }
    // The glow of dawn and dusk gathers on the horizon where the sun is.
    if w.1 > 0.0 {
        let p = Vec2::new(at(sky.sun).x, horizon);
        sky_mark(gpu::GLOW, p, half.y * 2.8, [1.0, 0.6, 0.3, w.1]);
    }
    let sun = at(sky.sun);
    sky_mark(gpu::GLOW, sun, body * 3.2, [1.0, 0.92, 0.6, 0.55 * (1.0 - w.2)]);
    sky_mark(gpu::CIRCLE, sun, body / 0.62, mix_alpha(mix3([1.0, 0.86, 0.38], [1.0, 0.64, 0.30], w.1), 1.0));
    if sky.night > 0.0 {
        let moon = at(sky.moon);
        sky_mark(gpu::GLOW, moon, body * 2.6, [0.85, 0.9, 1.0, 0.4 * sky.night]);
        sky_mark(gpu::CIRCLE, moon, body * 0.9 / 0.62, [0.93, 0.93, 0.86, sky.night]);
    }
    let land = blend(w, [0.33, 0.50, 0.29], [0.28, 0.26, 0.30], [0.05, 0.075, 0.09]);
    let mut hills = Instance::new(gpu::HILLS | gpu::IN_SKY, middle.into(), 0.0, mix_alpha(land, 1.0));
    hills.size = half.into();
    out.push(hills);
    let mut frame = Instance::new(gpu::FRAME | gpu::FREE, middle.into(), 0.0, [1.0; 4]);
    frame.size = (half + Vec2::splat(2.0)).into();
    out.push(frame);
    strip
}

fn mix_alpha(c: [f32; 3], a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], a]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_crosses_by_day_and_the_moon_by_night() {
        let foot = Vec2::new(500.0, 300.0);
        let place = |hour: f32| {
            let sky = Sky::of(&Environment::at(hour, 0.25));
            let mut out = Vec::new();
            let strip = draw(foot, 1.0, hour, &sky, &mut out);
            (sky, strip)
        };
        // Up on the left in the morning, high at noon, low on the right in the evening.
        let (morning, strip) = place(8.0);
        let (noon, _) = place(12.0);
        let (evening, _) = place(16.0);
        let horizon = strip[1] + strip[3] * HORIZON;
        assert!(morning.sun.y > 0.0 && noon.sun.y > morning.sun.y && evening.sun.y > 0.0);
        assert!(-morning.sun.x < 0.0 && -evening.sun.x > 0.0, "the sun goes from east to west");
        assert!(strip[1] - strip[3] > foot.y, "the strip is under the map");
        assert!(horizon < strip[1] + strip[3]);
        // At night the moon is out and crosses the same way.
        let (late, _) = place(22.0);
        let (small, _) = place(2.0);
        assert_eq!((noon.night, late.night), (0.0, 1.0));
        assert!(late.moon.y > 0.0 && -late.moon.x < -small.moon.x);
    }
}
