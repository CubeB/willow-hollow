//! The time under the corner map (#68, #216): the part of the season and the hour in
//! words, "Late summer – 8:54 PM", and under them a line for the horizon with a dashed
//! circle about its middle, on which the sun and the moon sit opposite each other and go
//! round with the day.
//!
//! The words say what a face with hands said only to someone who reads clocks, and say
//! the season too, which nothing else on the screen did. The circle says the rest at a
//! glance: whichever of the sun and the moon is above the line is up in the sky now, and
//! how high it stands is how far into its day or night it is.

use glam::{Vec2, Vec3};

use super::{
    Label,
    gpu::{self, Instance},
    names,
};
use crate::env::Environment;

/// Where the sun is, as the renderer has it (`Environment::sun_pos`), for the circle.
#[derive(Clone, Copy, Debug)]
pub struct Sky {
    /// Toward the sun, even at night.
    pub sun: Vec3,
}

impl Sky {
    pub fn of(env: &Environment) -> Self {
        Self { sun: env.sun_pos }
    }
}

impl Default for Sky {
    fn default() -> Self {
        Self::of(&Environment::at(12.0, 0.3))
    }
}

/// The hour on a twelve-hour clock: "8:54 PM", "12:05 AM".
pub fn twelve(hour: f32) -> String {
    let minutes = (hour.rem_euclid(24.0) * 60.0).floor() as u32 % (24 * 60);
    let (h, m) = (minutes / 60, minutes % 60);
    let shown = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{shown}:{m:02} {}", if h < 12 { "AM" } else { "PM" })
}

/// The part of the season and the hour, as the corner map has them: "Late summer – 8:54
/// PM". The season is the journal's (`Stamp::season`), so the two never disagree.
pub fn words(date: f32, hour: f32) -> String {
    let season = crate::journal::Stamp { date, ..Default::default() }.season();
    let mut c = season.chars();
    let season: String = c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect());
    format!("{season} \u{2013} {}", twelve(hour))
}

/// Which way from the circle's middle the sun is, on the screen (y down), a unit vector.
/// Looking south, as the sky is seen from the land: the sun comes up on the left (east)
/// and goes down on the right, so its height above the line is its height in the sky.
/// Only should it stand straight over the south point of the horizon, where it has no
/// way east or west to go by, is its place taken from the hour instead.
pub fn sun_way(sky: &Sky, hour: f32) -> Vec2 {
    let way = Vec2::new(-sky.sun.x, -sky.sun.y);
    if way.length_squared() > 0.05 * 0.05 {
        return way.normalize();
    }
    let a = (hour.rem_euclid(24.0) - 6.0) / 12.0 * std::f32::consts::PI;
    Vec2::new(-a.cos(), -a.sin())
}

/// The time under a map `width` pixels wide whose foot is at `foot` (its middle and the y
/// of its lower edge), `s` the scale of sizes, on `date` (0 to 1 from the spring equinox)
/// at `hour`. Returns the y of the foot of what it drew, for anything to go under it.
pub fn draw(foot: Vec2, width: f32, s: f32, date: f32, hour: f32, sky: &Sky, out: &mut Vec<Instance>, labels: &mut Vec<Label>) -> f32 {
    let top = foot.y + 6.0 * s;
    let r = 13.0 * s;
    let text_y = top + 11.0 * s;
    let horizon = top + 25.0 * s + r;
    let bottom = horizon + r + 9.0 * s;
    // A panel as dark as the map's under it, for the words and the circle to read on
    // over whatever the world is behind.
    let mut panel = Instance::new(gpu::BOX | gpu::FREE, [foot.x, (top + bottom) * 0.5], 0.0, [0.075, 0.095, 0.125, 0.78]);
    // A box is drawn three pixels in from its size, for its shadow.
    panel.size = [width * 0.5 + 3.0, (bottom - top) * 0.5 + 3.0];
    out.push(panel);

    let text = words(date, hour);
    let size = (13.0 * s).min((width - 14.0 * s) / names::width(&text, 1.0).max(1.0));
    labels.push(Label { pos: [foot.x, text_y], text, size, color: [250, 248, 240, 240], left: false, right: false });

    let middle = Vec2::new(foot.x, horizon);
    // The circle they go round, dashed, fainter under the line (see minimap.wgsl).
    let mut ring = Instance::new(gpu::DASHED | gpu::FREE, middle.into(), r + 2.0, [0.95, 0.935, 0.89, 0.8]);
    ring.size = [r + 2.0; 2];
    out.push(ring);
    // The horizon, reaching well out either side of the circle.
    let mut line = Instance::new(gpu::LINE | gpu::FREE, middle.into(), 0.0, [0.95, 0.935, 0.89, 0.95]);
    line.size = [r + 26.0 * s, 1.0 + 0.4 * s];
    out.push(line);

    // Whichever is under the line is dimmed, as it is down.
    let sun = sun_way(sky, hour);
    let up = |way: Vec2| if way.y <= 0.0 { 1.0 } else { 0.4 };
    let at = middle + sun * r;
    out.push(Instance::new(gpu::GLOW | gpu::FREE, at.into(), 9.0 * s, [1.0, 0.86, 0.5, 0.7 * up(sun)]));
    out.push(Instance::new(gpu::CIRCLE | gpu::FREE, at.into(), 6.4 * s, [1.0, 0.80, 0.32, up(sun)]));
    let moon = -sun;
    let at = middle + moon * r;
    out.push(Instance::new(gpu::GLOW | gpu::FREE, at.into(), 7.0 * s, [0.80, 0.86, 1.0, 0.4 * up(moon)]));
    out.push(Instance::new(gpu::MOON | gpu::FREE, at.into(), 4.6 * s, [0.93, 0.93, 0.86, up(moon)]));
    bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hour_reads_on_a_twelve_hour_clock() {
        assert_eq!(twelve(20.9), "8:54 PM");
        assert_eq!(twelve(0.05), "12:03 AM");
        assert_eq!(twelve(12.5), "12:30 PM");
        assert_eq!(twelve(11.999), "11:59 AM");
        assert_eq!(twelve(23.99), "11:59 PM");
        assert_eq!(twelve(24.0), "12:00 AM");
        assert_eq!(twelve(9.0), "9:00 AM");
    }

    #[test]
    fn the_words_give_the_part_of_the_season_and_the_hour() {
        // Late summer runs from two thirds of the way through the summer quarter.
        assert_eq!(words(0.25 + 0.25 * 0.8, 20.9), "Late summer \u{2013} 8:54 PM");
        assert_eq!(words(0.01, 6.0), "Early spring \u{2013} 6:00 AM");
        assert_eq!(words(0.75 + 0.25 * 0.5, 0.0), "Midwinter \u{2013} 12:00 AM");
    }

    /// Whichever of the sun and the moon is up in the sky is over the line, and the sun
    /// goes from the left to the right through the day.
    #[test]
    fn the_sun_is_over_the_line_by_day_and_the_moon_by_night() {
        let way = |hour: f32| sun_way(&Sky::of(&Environment::at(hour, 0.25)), hour);
        let (morning, noon, evening, midnight) = (way(8.0), way(12.0), way(16.0), way(0.0));
        assert!(morning.y < 0.0 && noon.y < morning.y && evening.y < 0.0, "{morning} {noon} {evening}");
        assert!(morning.x < 0.0 && evening.x > 0.0, "the sun goes from east to west: {morning} {evening}");
        // At midnight the sun is under the line, so the moon, opposite it, is over it.
        assert!(midnight.y > 0.0 && (-midnight).y < 0.0, "{midnight}");
        for hour in [0.0, 3.0, 6.0, 9.0, 12.0, 15.0, 18.0, 21.0] {
            let sky = Sky::of(&Environment::at(hour, 0.6));
            let w = sun_way(&sky, hour);
            assert!((w.length() - 1.0).abs() < 1e-4);
            assert_eq!(w.y < 0.0, sky.sun.y > 0.0, "{hour}: the sun is drawn up exactly when it is up");
        }
    }

    /// The longest words there are fit under the corner map at its smallest.
    #[test]
    fn the_longest_words_fit_under_the_map() {
        let s = 0.75;
        let width = 140.0;
        let mut out = Vec::new();
        for date in (0..48).map(|k| k as f32 / 48.0 + 0.001) {
            for hour in [10.0f32, 12.9, 22.99] {
                let mut labels = Vec::new();
                draw(Vec2::new(500.0, 200.0), width, s, date, hour, &Sky::default(), &mut out, &mut labels);
                let l = &labels[0];
                assert!(names::width(&l.text, l.size) <= width - 14.0 * s + 0.01, "{}", l.text);
                assert!(l.size >= 9.0, "{} is written {} tall", l.text, l.size);
            }
        }
    }
}
