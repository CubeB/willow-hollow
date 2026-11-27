//! The travellers' handcart (#212): the settlements' own, as it stands in their yards and
//! lanes (`fittings::Fitting::Handcart`), built once for each country and load and drawn as
//! boxes, so that it can be lifted by its handle bar and let down onto its legs, and roll
//! on its wheels as it goes.
//!
//! In the cart's own frame, as `Brush` has it, x is ahead (the way its shafts point), y up
//! and z across, in metres, with its middle at the middle of its bed, on the ground.

use std::sync::OnceLock;

use glam::Vec3;
use voxel::Materials;
use worldgen::{
    features::{
        fittings::{self, Fitting},
        landmarks::Palette,
    },
    settlements::Region,
};

/// The middle of the cart, in the fitting's cells (a tenth of a metre) along its length
/// and across it: the middle of its bed.
const MIDDLE: (f32, f32) = (6.0, 6.0);
/// The axle the cart tips on as its handles are lifted, the middle of its wheels; and the
/// middle of its handle bar, both in the cart's frame with the cart let down.
pub const AXLE: (f32, f32) = (0.05, 0.45);
pub const BAR: (f32, f32) = (1.35, 0.55);
/// Where the bed's front board is, along the cart: what the long shafts of a cart drawn by
/// a beast are fixed to, in place of its handles.
pub const FRONT: f32 = 0.6;
/// The wheels' radius, for how far they turn as it rolls.
pub const WHEEL: f32 = 0.45;

/// One box of the cart, in its frame: its middle and size, in metres, and its colour.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub mid: Vec3,
    pub size: Vec3,
    pub color: [f32; 3],
    /// Part of a wheel, which turns about the axle as the cart rolls.
    pub wheel: bool,
    /// The handles and the bar between them, and the legs they rest on when it is let
    /// down: what a cart drawn by a beast has long shafts instead of.
    pub handles: bool,
}

fn materials() -> &'static Materials {
    static MATS: OnceLock<Materials> = OnceLock::new();
    MATS.get_or_init(worldgen::materials::build)
}

/// The handcart of `region`'s settlements, loaded as `load` has it: the very cart that
/// stands in their yards, of their own timber.
pub fn build(region: Region, load: u32) -> Vec<Part> {
    let biome = region.biome();
    let palette = Palette::local(biome, worldgen::materials::bedrock(biome).0);
    let fitted = fittings::build(Fitting::Handcart.local(region), &palette, load, false);
    let mats = materials();
    fitted
        .fine
        .iter()
        .map(|b| {
            let (lo, hi) = (Vec3::from(b.lo.map(|v| v as f32)), Vec3::from(b.hi.map(|v| v as f32)));
            let mid = (lo + hi) * 0.5;
            let c = mats.get(b.voxel).color;
            Part {
                mid: Vec3::new((mid.x - MIDDLE.0) * 0.1, mid.y * 0.1, (mid.z - MIDDLE.1) * 0.1),
                size: (hi - lo) * 0.1,
                color: c.map(|v| (v as f32 / 255.0).powf(2.2)),
                // The two wheels are the only parts one cell thick at either side.
                wheel: (b.lo[2] == 0 && b.hi[2] == 1) || (b.lo[2] == 11 && b.hi[2] == 12),
                // The handles reach out ahead of the bed, and the legs stand under its front.
                handles: b.lo[0] >= 11 && b.lo[1] < 6,
            }
        })
        .collect()
}

/// How far a cart is tipped back on its axle, `tip` radians, for its handle bar to be
/// `high` metres over the ground under it, and how far ahead of its middle the bar then is.
pub fn tipped_for(high: f32) -> (f32, f32) {
    let (bx, by) = (BAR.0 - AXLE.0, BAR.1 - AXLE.1);
    let (r, phi) = (bx.hypot(by), by.atan2(bx));
    let a = ((high - AXLE.1) / r).clamp(-0.9, 0.9).asin();
    (a - phi, AXLE.0 + r * a.cos())
}

/// Where part `p` is and how it is turned, with the cart tipped `tip` radians on its axle
/// (its front up) and its wheels turned `roll` radians: its middle in the cart's frame, and
/// its pitch.
pub fn placed(p: &Part, tip: f32, roll: f32) -> (Vec3, f32) {
    let axle = Vec3::new(AXLE.0, AXLE.1, 0.0);
    let turn = |v: Vec3, a: f32| {
        let (s, c) = a.sin_cos();
        Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z)
    };
    let rel = p.mid - axle;
    let (rel, pitch) = if p.wheel { (turn(rel, roll), roll) } else { (rel, 0.0) };
    (axle + turn(rel, tip), pitch + tip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cart_is_the_villages_own_with_its_handles_where_they_are_held() {
        let parts = build(Region::Temperate, 7);
        assert!(parts.iter().filter(|p| p.wheel).count() >= 8, "a cart without its wheels");
        // The bar between the handles is where BAR says, across the cart.
        assert!(parts.iter().any(|p| p.handles && (p.mid.x - BAR.0).abs() < 0.01 && (p.mid.y - BAR.1).abs() < 0.01 && p.size.z > 0.5), "no handle bar at {BAR:?}");
        // Let down, it stands on its wheels and legs on the ground and nothing is in it.
        let low = parts.iter().map(|p| p.mid.y - p.size.y * 0.5).fold(f32::MAX, f32::min);
        assert!(low.abs() < 1e-4, "the cart's foot is {low} m off the ground");
        // Lifted, the bar is at the height asked for and the legs come off the ground.
        for high in [0.75f32, 0.85, 0.95] {
            let (tip, ahead) = tipped_for(high);
            let bar = parts.iter().find(|p| p.handles && (p.mid.x - BAR.0).abs() < 0.01 && p.size.z > 0.5).expect("a bar");
            let (at, _) = placed(bar, tip, 0.0);
            assert!((at.y - high).abs() < 0.01 && (at.x - ahead).abs() < 0.01, "bar at {at} for {high}");
            assert!(tip > 0.0 && tip < 0.5);
        }
    }
}
