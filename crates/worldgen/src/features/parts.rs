//! Parts for built things, modelled directly in 0.4 m voxels (not the 0.8 m blocks the
//! older landmark code lays out in): lantern posts in five styles, and the trims that
//! stop a block structure reading as a heap of cubes.
//!
//! Every part takes its colours from a [`Palette`], so a lantern in the desert is
//! sandstone and acacia and one in the redwoods is mossy rock and red timber.
//!
//! A lantern beside a trail is the plainest of them: a pole of sticks bound together
//! with a lamp hung from an arm, and most of those are not lit (see [`put_out`]).
//!
//! A lantern is two things. Its voxels are a sturdy silhouette that reads from far off
//! and holds the lit voxel the renderer lights the ground from. Its fine parts, 0.1 m
//! boxes drawn like plants (see [`voxel::mesh::PlantBox`]), are what make it look made
//! up close: framed glass, a cap with an overhang and finial, a bracket, hook and chain,
//! a moulded base and a small flame under the cap. Fine parts never hold anything up:
//! every voxel touches another, so a lantern is whole even where plants are not drawn.

use glam::IVec3;
use voxel::{Voxel, mesh::{CELLS, PlantBox}};

use super::{landmarks::Palette, shape::{Rng, Shape, rotate}};
use crate::materials as mat;

/// How a lantern is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LampStyle {
    /// A post with a framed lamp on top, under a vented cap and finial.
    Post,
    /// A shepherd's crook: an arm with a hooked end, the lamp hanging in the hook.
    Crook,
    /// A stone lantern: tiered base, latticed fire box, a roof with upturned corners.
    Stone,
    /// A crossbar with a hooked end each side, a lamp hanging in each.
    Pair,
    /// Two posts under a lintel, a lamp on a tie beam between them, chained above.
    Gate,
    /// Two sticks bound into a pole, an arm lashed across the top and a lamp hung from
    /// it: what is put up beside a trail. Its pole and arm are fine parts only, so from
    /// far off, where those are not drawn, only its lamp shows.
    Stick,
}

impl LampStyle {
    pub const ALL: [LampStyle; 5] = [LampStyle::Post, LampStyle::Crook, LampStyle::Stone, LampStyle::Pair, LampStyle::Gate];

    /// A style for a lamp post at a landmark, from a hash, favouring the plain post. The
    /// gate is left out: it is too wide for the corners of a site.
    pub fn pick(hash: u32) -> Self {
        match hash % 8 {
            0..=2 => LampStyle::Post,
            3..=4 => LampStyle::Crook,
            5 => LampStyle::Stone,
            _ => LampStyle::Pair,
        }
    }

    /// Whether the style's long axis is wide enough to want laying along a trail.
    pub fn is_wide(self) -> bool {
        matches!(self, LampStyle::Pair | LampStyle::Gate)
    }
}

/// The voxels of a lantern post `height` voxels tall to the lamp, standing on the ground
/// with its footing below. The origin column is the post (for a gate, the middle between
/// its posts), the first layer above the ground is `y = 0`, and the arm of a crook points
/// along +X unless `turns` says otherwise.
pub fn lantern(style: LampStyle, p: &Palette, height: i32, turns: u32) -> Vec<(IVec3, Voxel)> {
    lantern_parts(style, p, height, turns).0
}

/// A lantern's voxels and its fine parts, the parts in cells (1/[`CELLS`] voxel) of the
/// same model space.
pub fn lantern_parts(style: LampStyle, p: &Palette, height: i32, turns: u32) -> (Vec<(IVec3, Voxel)>, Vec<PlantBox>) {
    lantern_parts_spanning(style, p, height, turns, GATE_HALF)
}

/// The usual distance of a gate's posts either side of its middle, and the least: the
/// way between them is then five voxels (2 m) wide, in keeping with its height.
pub const GATE_HALF: i32 = 3;
/// The furthest a gate's posts stand either side of its middle: its lintel, one voxel
/// further out each side, is then 11 voxels wide.
pub const GATE_HALF_MAX: i32 = 4;
/// Clear height under a gate's tie beam, in voxels: 2.4 m, well over a walker's head.
pub const GATE_CLEAR: i32 = 6;

/// [`lantern_parts`], with a gate's posts `half` voxels either side of its middle (up to
/// [`GATE_HALF_MAX`]), so it spans a wider trail. Other styles ignore `half`.
pub fn lantern_parts_spanning(style: LampStyle, p: &Palette, height: i32, turns: u32, half: i32) -> (Vec<(IVec3, Voxel)>, Vec<PlantBox>) {
    let mut s = Shape::raw();
    paint_lantern_spanning(&mut s, style, p, IVec3::ZERO, height, turns, half);
    let fine = s.take_fine();
    (s.into_voxels(), fine)
}

/// Turns a box of model cells (`hi` exclusive) by quarter turns about the middle of voxel
/// column 0, just as [`rotate`] turns voxels.
pub fn rotate_box(lo: IVec3, hi: IVec3, turns: u32) -> (IVec3, IVec3) {
    let c = IVec3::new(CELLS / 2, 0, CELLS / 2);
    let (a, b) = (rotate(lo - c, turns) + c, rotate(hi - c, turns) + c);
    (a.min(b), a.max(b))
}

/// Moves fine parts made in model space to where the model stands: turned, then with
/// model voxel 0 at voxel `origin`. A sheet of cloth's corners turn with it.
pub fn place_fine(parts: &[PlantBox], origin: IVec3, turns: u32) -> Vec<PlantBox> {
    parts
        .iter()
        .map(|b| {
            let (lo, hi) = rotate_box(IVec3::from_array(b.lo), IVec3::from_array(b.hi), turns);
            PlantBox { lo: (lo + origin * CELLS).to_array(), hi: (hi + origin * CELLS).to_array(), ..super::cloth::turned(b, turns) }
        })
        .collect()
}

/// Lays fine parts into a shape for one lantern: each box is given in cells from the
/// corner of a voxel of the lantern, before the lantern is turned.
struct Fine<'a> {
    s: &'a mut Shape,
    at: IVec3,
    turns: u32,
}

impl Fine<'_> {
    fn put(&mut self, voxel: IVec3, lo: (i32, i32, i32), hi: (i32, i32, i32), v: Voxel) {
        let base = voxel * CELLS;
        let (lo, hi) = rotate_box(base + IVec3::from(lo), base + IVec3::from(hi), self.turns);
        let at = self.at * CELLS;
        debug_assert!(lo.cmplt(hi).all(), "empty fine part");
        // Fixed to the lantern, never swaying.
        self.s.add_fine(PlantBox { lo: (lo + at).to_array(), hi: (hi + at).to_array(), voxel: v, sway_lo: false, sway_hi: false, thin: 0, season: 0, flap: 0 });
    }

    /// Thin frames round the lit voxel `l`, so it reads as four panes of glass: a rail
    /// round its foot and its head, and a mullion up each corner between the panes.
    fn glazing(&mut self, l: IVec3, frame: Voxel) {
        self.put(l, (-1, -1, -1), (5, 1, 5), frame);
        self.put(l, (-1, 3, -1), (5, 5, 5), frame);
        for (x, z) in [(0, 0), (4, 0), (0, 4), (4, 4)] {
            self.put(l, (x - 1, 1, z - 1), (x + 1, 3, z + 1), frame);
        }
    }

    /// A whole lamp round the lit voxel `l`: the glazing, a vent `vent` cells tall above
    /// it with the flame showing through it on its candle, and a cap of `tiers` steps
    /// whose first overhangs the frame. Returns the height of the top of the cap, in
    /// cells above the foot of `l`.
    fn lamp(&mut self, l: IVec3, frame: Voxel, cap: Voxel, vent: i32, tiers: i32) -> i32 {
        self.glazing(l, frame);
        let top = 5 + vent;
        for (x, z) in [(0, 0), (4, 0), (0, 4), (4, 4)] {
            self.put(l, (x - 1, 5, z - 1), (x + 1, top, z + 1), frame);
        }
        // The candle's flame, a little off centre, as flames are.
        self.put(l, (1, 5, 1), (3, 6, 3), mat::LANTERN);
        if vent > 1 {
            self.put(l, (1, 6, 2), (2, 7, 3), mat::LANTERN);
        }
        for k in 0..tiers {
            let r = 2 - k;
            self.put(l, (-r, top + k, -r), (4 + r, top + k + 1, 4 + r), cap);
        }
        top + tiers
    }

    /// A lamp hung from the underside of voxel `l + (0, drop, 0)`: a drip below the
    /// glass, a ring on the cap, chain links up to a plate under the arm.
    fn hanging(&mut self, l: IVec3, drop: i32, frame: Voxel, cap: Voxel) {
        self.put(l, (1, -3, 1), (3, -1, 3), frame);
        let top = self.lamp(l, frame, cap, 1, 2);
        let arm = drop * CELLS;
        self.chain(l, top, arm, frame);
    }

    /// A ring on a cap at height `from` and chain links up to a plate under an arm at
    /// `to`, all in cells above the foot of `l`. Links alternate their flat side.
    fn chain(&mut self, l: IVec3, from: i32, to: i32, metal: Voxel) {
        self.put(l, (1, from, 1), (3, from + 1, 3), metal);
        let mut y = from + 1;
        let mut flat = false;
        while y < to - 1 {
            let next = (y + 2).min(to - 1);
            if flat {
                self.put(l, (2, y, 1), (3, next, 3), metal);
            } else {
                self.put(l, (1, y, 2), (3, next, 3), metal);
            }
            flat = !flat;
            y = next;
        }
        // The hook's plate under the arm.
        self.put(l, (0, to - 1, 1), (4, to, 3), metal);
    }

    /// A stepped strut under an arm, from the side of the post (voxel column `post`) up
    /// into the arm's underside at voxel layer `arm`, reaching one voxel out along `dir`
    /// (+1 or -1 in x).
    fn strut(&mut self, post: IVec3, arm: i32, dir: i32, wood: Voxel) {
        let at = IVec3::new(post.x, arm - 2, post.z);
        for k in 0..4 {
            let (x0, x1) = if dir > 0 { (4 + k, 5 + k) } else { (-1 - k, -k) };
            self.put(at, (x0, 4 + k, 1), (x1, 6 + k, 3), wood);
        }
    }

    /// A moulded foot round the post at voxel `post`: a broad step and a narrower bead.
    fn moulding(&mut self, post: IVec3, stone: Voxel) {
        self.put(post, (-2, 0, -2), (6, 1, 6), stone);
        self.put(post, (-1, 1, -1), (5, 2, 5), stone);
    }

    /// A finial on top of voxel `on`, or at `y` cells above its foot.
    fn finial(&mut self, on: IVec3, y: i32, neck: Voxel, knob: Voxel) {
        self.put(on, (1, y, 1), (3, y + 1, 3), neck);
        self.put(on, (1, y + 1, 1), (3, y + 3, 3), knob);
    }
}

/// Puts a lantern into a shape, with its foot at voxel `at` (the first layer above the
/// ground), and its fine parts with it.
pub fn paint_lantern(s: &mut Shape, style: LampStyle, p: &Palette, at: IVec3, height: i32, turns: u32) {
    paint_lantern_spanning(s, style, p, at, height, turns, GATE_HALF);
}

/// [`paint_lantern`], with a gate's posts `half` voxels either side of its middle.
pub fn paint_lantern_spanning(s: &mut Shape, style: LampStyle, p: &Palette, at: IVec3, height: i32, turns: u32, half: i32) {
    let half = half.clamp(GATE_HALF, GATE_HALF_MAX);
    // A gate is walked under, so it stands taller than a post: its tie beam, the lowest
    // thing across the way, is at least `GATE_CLEAR` up.
    // Any other stands its lamp at a head's height or over it (#211): a hung lamp at least
    // two metres up, a post's lamp on top of a post of nearly three.
    let h = if style == LampStyle::Gate { (height + 3).clamp(GATE_CLEAR + 3, GATE_CLEAR + 4) } else { height.max(LOWEST) };
    let mut voxels: Vec<(IVec3, Voxel)> = Vec::new();
    let mut put = |x: i32, y: i32, z: i32, v: Voxel| voxels.push((IVec3::new(x, y, z), v));
    let v = IVec3::new;
    let iron = mat::CHARCOAL;
    // A footing running down into the ground, so nothing floats on uneven land, and a
    // plus-shaped stone base on it; but a gate stands on its two posts' own footings,
    // leaving the way between them clear.
    if !matches!(style, LampStyle::Gate | LampStyle::Stick) {
        for y in -3..0 {
            put(0, y, 0, p.stone_dark);
        }
        for (x, z) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
            put(x, 0, z, p.stone_dark);
        }
        // The arms of the base go down a voxel too, so that where the ground falls away
        // to one side they still stand on it rather than over it (#211).
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            put(x, -1, z, p.stone_dark);
        }
    }
    // The voxels first, turned as they go in; the fine parts after, in their own pass.
    match style {
        LampStyle::Post => {
            put(0, 1, 0, p.stone);
            for y in 2..h {
                put(0, y, 0, p.wood);
            }
            put(0, h, 0, mat::LANTERN);
        }
        LampStyle::Crook => {
            // The lamp hangs two voxels below the arm, in the curl of its end.
            let (l, arm) = (h - 2, h + 1);
            put(0, 1, 0, p.stone);
            for y in 2..=arm {
                put(0, y, 0, p.wood);
            }
            put(0, arm + 1, 0, p.roof);
            for x in 1..=3 {
                put(x, arm, 0, p.wood);
            }
            for y in l..arm {
                put(3, y, 0, p.wood);
            }
            put(2, l, 0, mat::LANTERN);
        }
        LampStyle::Stone => {
            // A tiered stone lantern, its fire box at a head's height (#211).
            let l = STONE_LAMP;
            for y in 1..l - 1 {
                put(0, y, 0, p.stone);
            }
            for (x, z) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                put(x, l - 1, z, p.stone_dark);
            }
            put(0, l, 0, mat::LANTERN);
            for (x, z) in [(1, 1), (-1, 1), (1, -1), (-1, -1)] {
                put(x, l, z, p.stone);
            }
            for x in -1..=1 {
                for z in -1..=1 {
                    put(x, l + 1, z, p.roof);
                }
            }
            put(0, l + 2, 0, p.roof);
            put(0, l + 3, 0, p.stone);
        }
        LampStyle::Pair => {
            let (l, arm) = (h - 2, h + 1);
            put(0, 1, 0, p.stone);
            for y in 2..=arm {
                put(0, y, 0, p.wood);
            }
            put(0, arm + 1, 0, p.accent);
            for x in -3..=3 {
                put(x, arm, 0, p.wood);
            }
            for x in [-3, 3] {
                for y in l..arm {
                    put(x, y, 0, p.wood);
                }
            }
            for x in [-2, 2] {
                put(x, l, 0, mat::LANTERN);
            }
        }
        LampStyle::Gate => {
            // Posts `half` voxels either side, the lamp on a tie beam between them.
            let (l, lintel) = (h - 2, h + 1);
            for x in [-half, half] {
                for y in -3..0 {
                    put(x, y, 0, p.stone_dark);
                }
                put(x, 0, 0, p.stone_dark);
                put(x, 1, 0, p.stone);
                for y in 2..lintel {
                    put(x, y, 0, p.wood);
                }
            }
            for x in -(half - 1)..=half - 1 {
                put(x, l - 1, 0, p.wood);
            }
            put(0, l, 0, mat::LANTERN);
            for x in -(half + 1)..=half + 1 {
                put(x, lintel, 0, p.wood);
            }
            for x in -half..=half {
                put(x, lintel + 1, 0, p.roof);
            }
        }
        LampStyle::Stick => {
            // Only the lamp is a voxel, hung three below the arm at the top of the pole.
            put(1, stick_arm(h) - 3, 0, mat::LANTERN);
        }
    }
    for (q, voxel) in voxels {
        let r = rotate(q, turns);
        s.paint(at + IVec3::new(r.x, q.y, r.z), voxel);
    }

    let mut f = Fine { s, at, turns };
    match style {
        LampStyle::Post => {
            f.moulding(v(0, 1, 0), p.stone);
            // A collar where the post meets the lamp.
            f.put(v(0, h - 1, 0), (-1, 1, -1), (5, 3, 5), p.wood);
            let top = f.lamp(v(0, h, 0), iron, p.roof, 2, 3);
            f.finial(v(0, h, 0), top, iron, p.accent);
        }
        LampStyle::Crook => {
            let (l, arm) = (h - 2, h + 1);
            f.moulding(v(0, 1, 0), p.stone);
            f.strut(v(0, 0, 0), arm, 1, p.wood);
            f.hanging(v(2, l, 0), arm - l, iron, iron);
            f.finial(v(0, arm + 1, 0), CELLS, iron, p.accent);
        }
        LampStyle::Stone => {
            let l = STONE_LAMP;
            f.moulding(v(0, 1, 0), p.stone);
            // A latticed window in the fire box.
            f.glazing(v(0, l, 0), p.wood);
            // A drip along the roof's edge, and its corners turned up.
            f.put(v(0, l + 1, 0), (-5, 1, -5), (9, 3, 9), p.roof);
            for (x, z) in [(-5, -5), (7, -5), (-5, 7), (7, 7)] {
                f.put(v(0, l + 1, 0), (x, 3, z), (x + 2, 6, z + 2), p.roof);
            }
            // A jewel finial on the top stone.
            f.put(v(0, l + 3, 0), (1, 4, 1), (3, 5, 3), p.stone_dark);
            f.put(v(0, l + 3, 0), (0, 5, 0), (4, 7, 4), p.stone);
            f.put(v(0, l + 3, 0), (1, 7, 1), (3, 9, 3), p.stone);
        }
        LampStyle::Pair => {
            let (l, arm) = (h - 2, h + 1);
            f.moulding(v(0, 1, 0), p.stone);
            for (x, dir) in [(-2, -1), (2, 1)] {
                f.strut(v(0, 0, 0), arm, dir, p.wood);
                f.hanging(v(x, l, 0), arm - l, iron, iron);
            }
            f.finial(v(0, arm + 1, 0), CELLS, iron, p.accent);
        }
        LampStyle::Gate => {
            let (l, lintel) = (h - 2, h + 1);
            for x in [-half, half] {
                f.moulding(v(x, 1, 0), p.stone);
            }
            // Knee braces from the posts in under the lintel.
            f.strut(v(-half, 0, 0), lintel, 1, p.wood);
            f.strut(v(half, 0, 0), lintel, -1, p.wood);
            let top = f.lamp(v(0, l, 0), iron, p.roof, 1, 2);
            f.chain(v(0, l, 0), top, (lintel - l) * CELLS, iron);
            f.finial(v(0, lintel + 1, 0), CELLS, iron, p.accent);
        }
        LampStyle::Stick => {
            let a = stick_arm(h);
            let twine = mat::CLOTH_PALE;
            // A pole of two sticks driven into the ground, the second thinner and shorter,
            // bound to the first in two places. Driven a good way in, so that the pole
            // still meets the ground where it falls away beside the trail (#211). The
            // second stick is on the far side from the lamp, and the pole stops under the
            // arm, and each binding stands clear of the lamp's frame, so that no face of
            // one lies on a face of another and flickers against it.
            f.put(v(0, 0, 0), (1, -2 * CELLS, 1), (3, a * CELLS, 3), p.wood);
            f.put(v(0, 0, 0), (0, -2 * CELLS + 2, 2), (1, (a - 1) * CELLS, 3), p.wood);
            for y in [CELLS * 2, a * CELLS - 17] {
                f.put(v(0, 0, 0), (-1, y, 0), (4, y + 1, 4), twine);
            }
            // The arm, lashed across the top of the pole and out over the trail.
            f.put(v(0, a, 0), (0, 0, 1), (CELLS + 3, 1, 3), p.wood);
            f.put(v(0, a, 0), (0, 1, 0), (4, 2, 4), twine);
            f.hanging(v(1, a - 3, 0), 3, iron, iron);
        }
    }
}

/// The layer of a stick lantern's arm, for a lantern `h` voxels tall: about three metres
/// up whatever the height asked for, so that the lamp hung three voxels under it is at a
/// head's height or a little over (#211), as a pole of sticks is never tall.
fn stick_arm(h: i32) -> i32 {
    h.clamp(7, 8)
}

/// The least height of a lantern's lamp, in voxels, but for a gate's and a stone
/// lantern's: a post's lamp is on top of a post this tall, a hung lamp two below it, so
/// that either burns at a head's height or over it (#211). It was 5, at shoulder height.
const LOWEST: i32 = 7;
/// The layer of a stone lantern's fire box: 2 to 2.4 metres up.
const STONE_LAMP: i32 = 5;

/// The fine parts of a lamp hung round the lit voxel `l` (which the caller fills with
/// [`mat::LANTERN`]) from the underside of the voxel `drop` above it, as a crook's lamp
/// hangs: its glazing, cap, drip and chain, in cells of the same model space. For a
/// lamp hung from a gate's beam or a bracket on a wall.
pub fn hung_lamp(l: IVec3, drop: i32, iron: Voxel) -> Vec<PlantBox> {
    let mut s = Shape::raw();
    Fine { s: &mut s, at: IVec3::ZERO, turns: 0 }.hanging(l, drop, iron, iron);
    s.take_fine()
}

/// Puts a lantern out: its lamps are cold glass rather than lit voxels, so they neither
/// shine nor light the ground about them, and the flame under each cap is gone.
pub fn put_out(voxels: &mut [(IVec3, Voxel)], fine: &mut Vec<PlantBox>) {
    fine.retain(|b| b.voxel != mat::LANTERN);
    for (_, v) in voxels.iter_mut() {
        if *v == mat::LANTERN {
            *v = mat::LANTERN_COLD;
        }
    }
}

/// Breaks up the hard outline of blocky stonework: some of the voxels standing out at the
/// corners and top edges of a stone block are chipped away, a few more worn down to the
/// darker rock, and rubble (a loose voxel) lies at the foot of some walls. Only stone is
/// touched, never timber, so stairs, floors and doors keep their shape.
pub fn weather_stone(s: &mut Shape, rng: &mut Rng, p: &Palette, chip: f32) {
    let stone = [p.stone, p.stone_dark, mat::MOSSY_STONE, mat::SANDSTONE, mat::SANDSTONE_DARK, mat::SLATE];
    let is_stone = |v: Option<Voxel>| v.is_some_and(|v| stone.contains(&v));
    let at = |s: &Shape, q: IVec3| s.get(q).filter(|v| *v != voxel::AIR);
    let mut chips = Vec::new();
    let mut worn = Vec::new();
    for q in s.snapshot() {
        let v = s.get(q);
        if !is_stone(v) {
            continue;
        }
        let open = |d: IVec3| at(s, q + d).is_none();
        let top = open(IVec3::Y);
        // Exposed on top and at least one side: an edge or a corner.
        let sides = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].iter().filter(|d| open(**d)).count();
        if top && sides >= 2 && rng.unit() < chip {
            chips.push(q);
        } else if (top || sides >= 1) && rng.unit() < chip * 0.5 {
            worn.push(q);
        }
    }
    for q in chips {
        s.paint(q, voxel::AIR);
    }
    for q in worn {
        let darker = if s.get(q) == Some(p.stone_dark) { p.stone } else { p.stone_dark };
        s.paint(q, darker);
    }
}

/// Faces that would flicker against each other where they are drawn (#211): two fine
/// parts with a face in the same plane, facing the same way and overlapping, or a fine
/// part with a face lying on a face of a voxel that shows. The depth buffer cannot tell
/// such faces apart, and whichever wins changes from pixel to pixel and frame to frame;
/// even two of one material shade differently across their corners. Each is named, a
/// line to a pair.
#[cfg(test)]
pub(crate) fn fighting(voxels: &[(IVec3, Voxel)], fine: &[PlantBox]) -> Vec<String> {
    use std::collections::HashSet;
    let solid: HashSet<IVec3> = voxels.iter().filter(|(_, v)| *v != voxel::AIR).map(|(q, _)| *q).collect();
    let mut out = Vec::new();
    // The rectangle of a face across the other two axes.
    let span = |b: &PlantBox, a: usize| {
        let (u, w) = ((a + 1) % 3, (a + 2) % 3);
        ((b.lo[u], b.hi[u]), (b.lo[w], b.hi[w]))
    };
    let overlap = |p: (i32, i32), q: (i32, i32)| (p.1.min(q.1) - p.0.max(q.0)).max(0);
    for (i, a) in fine.iter().enumerate() {
        for axis in 0..3 {
            let (au, aw) = span(a, axis);
            for (j, b) in fine.iter().enumerate().skip(i + 1) {
                let (bu, bw) = span(b, axis);
                let area = overlap(au, bu) * overlap(aw, bw);
                if area == 0 {
                    continue;
                }
                for (side, pa, pb) in [("low", a.lo[axis], b.lo[axis]), ("high", a.hi[axis], b.hi[axis])] {
                    if pa == pb {
                        out.push(format!("fine {i} {:?}..{:?} and {j} {:?}..{:?}: {side} faces along axis {axis}", a.lo, a.hi, b.lo, b.hi));
                    }
                }
            }
            // Against a voxel: a fine face on a voxel boundary, over the shown face of a
            // solid voxel it reaches into.
            for (plane, step) in [(a.lo[axis], -1), (a.hi[axis], 1)] {
                if plane.rem_euclid(CELLS) != 0 {
                    continue;
                }
                let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
                for vu in au.0.div_euclid(CELLS)..=(au.1 - 1).div_euclid(CELLS) {
                    for vw in aw.0.div_euclid(CELLS)..=(aw.1 - 1).div_euclid(CELLS) {
                        let mut q = IVec3::ZERO;
                        q[u] = vu;
                        q[w] = vw;
                        // The voxel inside the box at the face, and the one beyond it.
                        q[axis] = if step > 0 { plane / CELLS - 1 } else { plane / CELLS };
                        let mut beyond = q;
                        beyond[axis] += step;
                        if solid.contains(&q) && !solid.contains(&beyond) {
                            out.push(format!("fine {i} {:?}..{:?} lies on the face of voxel {q}", a.lo, a.hi));
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{biome::Biome, features::landmarks::Palette};

    #[test]
    fn no_lamp_has_faces_that_flicker() {
        let mut bad = Vec::new();
        for biome in [Biome::Desert, Biome::Deciduous, Biome::Taiga] {
            let p = Palette::of(biome);
            for style in [LampStyle::Post, LampStyle::Crook, LampStyle::Stone, LampStyle::Pair, LampStyle::Gate, LampStyle::Stick] {
                for height in 3..=10 {
                    for turns in 0..4 {
                        let (voxels, fine) = lantern_parts(style, &p, height, turns);
                        let found = fighting(&voxels, &fine);
                        if !found.is_empty() && !bad.iter().any(|(s, _): &(LampStyle, _)| *s == style) {
                            bad.push((style, format!("{style:?} {height} turned {turns}:\n{}", found.join("\n"))));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.into_iter().map(|b| b.1).collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn the_pot_over_a_hut_hearth_has_no_faces_that_flicker() {
        use crate::features::fittings::{self, Fitting};
        for biome in [Biome::Desert, Biome::Deciduous, Biome::Taiga] {
            let p = Palette::of(biome);
            for seed in 0..8 {
                let f = fittings::build(Fitting::HutHearth, &p, seed, false);
                let bad = fighting(&f.voxels, &f.fine);
                assert!(bad.is_empty(), "{biome:?} {seed}:\n{}", bad.join("\n"));
            }
        }
    }
}
