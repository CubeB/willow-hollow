//! Lamps the player lights (#211). Most of the lamps beside the trails and along the
//! lanes of the larger villages stand unlit, their glass cold (`parts::put_out`), as
//! the world makes them: only now and then has someone been by to light one. The player
//! can light any of them with E, standing by it, and it burns from then on.
//!
//! The world is made afresh from the seed and nothing in it changes, so a lamp lit is
//! kept here, by the voxel its cold glass is in, and saved with the world's other things
//! (`lamps-N.txt`, a line to a lamp). Over the cold glass a lit pane is drawn, and a
//! flame in the vent over it where it has one, and the field of light is given a light
//! there (`light::Lights::light`), as bright as a lamp the world lit itself.

use std::collections::BTreeMap;

use glam::{DVec3, IVec3, Vec3};
use worldgen::{materials as mat, scale::m64};

use crate::{
    Running,
    light::Lights,
    particles::{ParticleInstance, dither_edge},
    player::{Mode, WorldVoxels},
};

/// How far from the eye a lamp may be lit, in metres: an arm's reach up to a lamp over
/// the head, and a step toward it.
const REACH: f64 = 2.6;
/// How far off a lamp the player lit is drawn lit, in metres; beyond, its cold glass is
/// too small to tell from lit.
const SIGHT: f64 = 160.0;
/// How much of the way the eye looks a lamp must be in to be the one E lights: within
/// about 55 degrees of it.
const LOOKED_AT: f32 = 0.57;
/// How bright a lamp burns in the field of light, as a lantern the world lit does.
const BRIGHT: f32 = 1.0;
/// The highest bits of the key a lamp is lit by in the field of light, so that its keys
/// are its own.
const KEY_TAG: u64 = 0x1a4d << 48;

/// The lamps the player has lit in a world.
#[derive(Default)]
pub struct Lamps {
    /// Each by the voxel of its glass, with whether a flame shows in the vent over it.
    lit: BTreeMap<[i32; 3], bool>,
    /// Lit since the field of light was last told.
    kindle: bool,
    /// Changed since it was last saved.
    pub unsaved: bool,
    /// The cold lamps within reach of the player, as last looked for.
    near: Vec<IVec3>,
}

impl Lamps {
    /// Reads the lamps lit in a world back, leaving out any line that does not read.
    pub fn from_text(text: &str) -> Self {
        let mut lit = BTreeMap::new();
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("lamp = ") else { continue };
            let n: Vec<i32> = rest.split(',').filter_map(|v| v.trim().parse().ok()).collect();
            if let [x, y, z, flame] = n[..] {
                lit.insert([x, y, z], flame != 0);
            }
        }
        Self { kindle: !lit.is_empty(), lit, ..Default::default() }
    }

    pub fn to_text(&self) -> String {
        self.lit.iter().map(|(p, flame)| format!("lamp = {},{},{},{}\n", p[0], p[1], p[2], *flame as u8)).collect()
    }

    pub fn is_lit(&self, at: IVec3) -> bool {
        self.lit.contains_key(&at.to_array())
    }

    /// Lights the lamp whose cold glass is at `at`, with a flame in its vent if `flame`.
    /// Whether it was not lit already.
    pub fn light(&mut self, at: IVec3, flame: bool) -> bool {
        if self.lit.insert(at.to_array(), flame).is_some() {
            return false;
        }
        self.kindle = true;
        self.unsaved = true;
        self.near.retain(|&p| p != at);
        true
    }

    /// Tells the field of light of every lamp lit, once each time more are lit.
    pub fn kindle(&mut self, lights: &mut Lights) {
        if std::mem::take(&mut self.kindle) {
            for p in self.lit.keys() {
                let at = IVec3::from_array(*p);
                lights.light(key(at), heart(at), BRIGHT);
            }
        }
    }

    /// Looks again for the cold lamps within reach of an eye at `eye`.
    pub fn look(&mut self, voxels: &mut WorldVoxels, eye: DVec3) {
        let r = m64(REACH).ceil() as i32;
        self.near = cold_in(voxels, eye.floor().as_ivec3(), r, r).into_iter().filter(|p| !self.is_lit(*p) && heart(*p).distance(eye) <= m64(REACH)).collect();
    }

    /// The cold lamp within reach that the eye at `eye` looks most nearly toward, if it
    /// looks toward one at all.
    pub fn looked_at(&self, eye: DVec3, forward: Vec3) -> Option<IVec3> {
        self.near
            .iter()
            .map(|&p| (p, (heart(p) - eye).as_vec3().normalize_or_zero().dot(forward)))
            .filter(|&(_, c)| c >= LOOKED_AT)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(p, _)| p)
    }

    /// Draws the lamps lit near `cam`: a pane of lit glass over the cold, a hair larger
    /// than it so that it is always the one seen and never shares a face with it (no
    /// depth bias is needed, and none flickers), and a candle's flame in the vent.
    pub fn draw(&self, cam: DVec3, clock: f32, out: &mut Vec<ParticleInstance>) {
        for (p, &flame) in &self.lit {
            let at = IVec3::from_array(*p);
            let d = heart(at).distance(cam);
            if d > m64(SIGHT) {
                continue;
            }
            let from = out.len();
            draw_one(at, flame, cam, clock, out);
            crate::particles::dither_since(out, from, dither_edge(d, m64(SIGHT), m64(SIGHT * 0.12)));
        }
    }
}

/// The key a lamp is lit by in the field of light.
pub fn key(at: IVec3) -> u64 {
    let h = worldgen::noise::hash3(0x1a4d, at.x, at.y, at.z) as u64;
    KEY_TAG | (at.y as u16 as u64) << 32 | h
}

/// The middle of a lamp's glass, where its light comes from.
pub fn heart(at: IVec3) -> DVec3 {
    at.as_dvec3() + DVec3::splat(0.5)
}

/// The cold glass of the lamps in the voxels within `across` of `centre` each way across
/// the ground and `up` each way up and down.
pub fn cold_in(voxels: &mut WorldVoxels, centre: IVec3, across: i32, up: i32) -> Vec<IVec3> {
    let mut out = Vec::new();
    for z in centre.z - across..=centre.z + across {
        for x in centre.x - across..=centre.x + across {
            for y in centre.y - up..=centre.y + up {
                if voxels.voxel(x, y, z) == mat::LANTERN_COLD {
                    out.push(IVec3::new(x, y, z));
                }
            }
        }
    }
    out
}

/// Whether a lamp whose glass is at `at` has a vent over it for a flame to show in: open
/// air over the glass, as a post's lamp and a hung one have, not the roof of a stone
/// lantern.
pub fn vented(voxels: &mut WorldVoxels, at: IVec3) -> bool {
    voxels.voxel(at.x, at.y + 1, at.z) == voxel::AIR
}

/// How a candle burns this moment, about 1: it never burns quite steady.
fn candle(at: IVec3, clock: f32) -> f32 {
    let phase = (at.x * 7 + at.z * 13) as f32 * 0.37;
    1.0 + 0.06 * (clock * 9.0 + phase).sin() + 0.04 * (clock * 21.0 + phase * 2.0).sin()
}

fn draw_one(at: IVec3, flame: bool, cam: DVec3, clock: f32, out: &mut Vec<ParticleInstance>) {
    let base = (at.as_dvec3() - cam).as_vec3();
    // The colour of a lit lantern's voxel (`materials::LANTERN`), linear.
    let glass = [255u8, 198, 112].map(|c| (c as f32 / 255.0).powf(2.2));
    let burn = candle(at, clock);
    let mut put = |middle: Vec3, size: Vec3, color: [f32; 3], glow: f32| {
        out.push(ParticleInstance { pos: (base + middle).into(), yaw: 0.0, size: size.into(), glow, color: [color[0], color[1], color[2], 1.0], tilt: [0.0; 2], dissolve: 0.0 });
    };
    // A voxel and a little: 0.03 of one out from each face of the cold glass, which is
    // well inside the frame round it (a quarter of a voxel out).
    put(Vec3::splat(0.5), Vec3::splat(1.06), glass, 1.5 * burn);
    if flame {
        // The candle's flame in the vent, where a lit lamp's is (`parts::Fine::lamp`): a
        // tongue in two steps, its tip leaning as it flickers.
        let lean = 0.03 * (clock * 6.0 + at.x as f32).sin();
        let cell = 1.0 / voxel::mesh::CELLS as f32;
        put(Vec3::new(0.5, 1.0 + 1.5 * cell, 0.5), Vec3::new(2.0 * cell, cell, 2.0 * cell), [1.0, 0.62, 0.2], 2.2 * burn);
        put(Vec3::new(0.5 + lean, 1.0 + 2.25 * cell, 0.5), Vec3::new(cell, 0.5 * cell * burn.max(0.5) * 2.0, cell), [1.0, 0.85, 0.45], 2.8 * burn);
    }
}

impl Running {
    /// The cold lamp the player looks toward within reach, if they are on foot by one.
    fn lamp_near(&self) -> Option<IVec3> {
        (self.walking && self.player.mode == Mode::Walk && self.rest.is_none()).then(|| self.lamps.looked_at(self.player.eye(), self.camera.forward())).flatten()
    }

    /// What E does at a lamp, in words, if the player is at one unlit.
    pub(crate) fn lamp_prompt(&self) -> Option<String> {
        self.lamp_near().map(|_| "E to light the lamp".into())
    }

    /// Lights the cold lamp the player looks toward, if there is one in reach. Whether
    /// there was.
    pub(crate) fn light_lamp(&mut self) -> bool {
        let Some(at) = self.lamp_near() else { return false };
        let flame = vented(&mut self.voxels, at);
        if self.lamps.light(at, flame) {
            self.lamps.kindle(&mut self.lights);
            log::info!("lamp lit at {} {} {}", at.x, at.y, at.z);
            self.say("The lamp catches");
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lamps_lit_are_kept_and_read_back() {
        let mut lamps = Lamps::default();
        assert!(lamps.light(IVec3::new(10, -3, 40), true));
        assert!(!lamps.light(IVec3::new(10, -3, 40), true), "it was lit already");
        assert!(lamps.light(IVec3::new(-7, 22, 5), false));
        let back = Lamps::from_text(&format!("{}rubbish\nlamp = 1,2\n", lamps.to_text()));
        assert_eq!(back.to_text(), lamps.to_text());
        assert!(back.is_lit(IVec3::new(-7, 22, 5)) && !back.is_lit(IVec3::new(7, 22, 5)));
        assert!(back.kindle, "a world's lamps are lit again when it is loaded");
    }

    #[test]
    fn the_lamp_lit_is_the_one_looked_toward() {
        let mut lamps = Lamps::default();
        lamps.near = vec![IVec3::new(4, 10, 0), IVec3::new(-4, 10, 0)];
        let eye = DVec3::new(0.5, 9.0, 0.5);
        assert_eq!(lamps.looked_at(eye, Vec3::X), Some(IVec3::new(4, 10, 0)));
        assert_eq!(lamps.looked_at(eye, Vec3::NEG_X), Some(IVec3::new(-4, 10, 0)));
        assert_eq!(lamps.looked_at(eye, Vec3::Z), None, "looking away from both");
        assert_ne!(key(IVec3::new(4, 10, 0)), key(IVec3::new(-4, 10, 0)));
    }
}
