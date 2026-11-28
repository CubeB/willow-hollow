//! The village tree: the big old tree near a village, where people leave small things
//! among its roots, tie ribbons to its lower branches, and have worn a path round it.
//!
//! [`plant_all`] plants one for each settlement on the ground its layout keeps beside the
//! green, and dresses it. [`village_tree`] finds one where none was planted: the nearest
//! giant to the village's middle, or failing one the stoutest tree near. [`dress`] works out what the village has added to it, by how long
//! the village has stood: offerings and ribbons, as fine parts to stamp with the rest of
//! the village, and the [`WornRing`] of trodden ground round the trunk. The tree itself
//! is left as it grew, so it stands where it always would have, roots and all, and a
//! village that comes to it finds it as it is.
//!
//! Everything is decided from where the tree stands and the world's seed, so it comes out
//! the same however often it is asked for, whichever chunk draws it.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use glam::{IVec2, IVec3, Vec2};
use voxel::{
    Voxel,
    mesh::{CELLS, PlantBox},
};

use crate::{
    continent::Continent,
    features::{self, Library, Placement, cloth, landmarks::Palette, plants::Flower, roots, shape::rotate, trees::Species},
    macro_layout::MACRO_SIZE,
    materials as mat,
    noise::{hash2, hash3, perlin2, unit},
    scale::m,
    surface::{Cover, Sampler, Worn},
    settlements::{Age, Region, kit::components::public},
    trails::{Network, Stamp},
};

/// Plants a tree for every settlement on the ground its layout kept for one beside the
/// green, of the country's biggest kind, in a form whose crown keeps clear of the roofs
/// about it where one will; or where the layout kept none, takes the stoutest tree left
/// standing within the settlement. Then dresses each as the place's age has it: its
/// ribbons and offerings are stamped, and its worn ring and where it stands kept in `net`.
pub(crate) fn plant_all(c: &Continent, seed: u32, net: &mut Network) {
    let lib = Library::shared();
    // Each planted before any is looked for, so that each is grown with all the others in
    // the ground as the world will have them.
    let chosen: Vec<Option<features::Planted>> = (0..net.settlements.len())
        .map(|k| {
            let (at, _) = net.layouts.get(k)?.tree?;
            let l = &net.layouts[k];
            let room = net.plots[l.plots.clone()].iter().map(|p| gap(at, p.lo, p.hi)).fold(f32::MAX, f32::min);
            plant(c, seed, net, lib, at, room)
        })
        .collect();
    net.planted = chosen.iter().flatten().copied().collect();
    let origin = (c.desc.mx * MACRO_SIZE, c.desc.mz * MACRO_SIZE);
    let ks: Vec<usize> = (0..net.settlements.len()).collect();
    let net_now = &*net;
    let dressed = crate::trails::build::in_parallel(&ks, |&k| {
        let s = &net_now.settlements[k];
        let tree = match chosen[k] {
            Some(t) => {
                let margin = features::MAX_REACH + 1;
                let sampler = Sampler::with_network(c, seed, t.x - margin, t.z - margin, 2 * margin + 1, net_now);
                let at = (origin.0 + t.x, origin.1 + t.z);
                features::place(seed, lib, &sampler, t.x, t.z, 1, origin).into_iter().find(|p| (p.pos.x, p.pos.z) == at && p.species == t.species)
            }
            None => village_tree(c, seed, net_now, lib, Vec2::new(s.x as f32 + 0.5, s.z as f32 + 0.5), s.radius),
        }?;
        let age = match s.age {
            Age::Young => 0.1,
            Age::Established => 0.45,
            Age::Ancient => 0.8,
        } + 0.2 * unit(hash2(s.seed ^ 0x7ee1, 1, 2));
        Some((tree.pos - IVec3::new(origin.0, 0, origin.1), dress_at(c, seed, net_now, lib, &tree, age)))
    });
    net.village_trees = vec![None; net.settlements.len()];
    net.tree_knots = vec![Default::default(); net.settlements.len()];
    for (k, d) in dressed.into_iter().enumerate() {
        let Some((at, d)) = d else { continue };
        net.village_trees[k] = Some(at);
        net.tree_knots[k] = (d.knots, d.spare);
        net.add_stamp_with(Vec::new(), d.fine);
        net.rings.push(d.ring);
    }
}

/// How far beyond a settlement's edge a tree stands that its lanterns hang in (#203).
const LANTERNS_BY: f32 = m(12.0);
/// The least reach of a tree big enough to hang lanterns in, in voxels: one whose limbs
/// spread four metres from its trunk.
const LANTERN_TREE: i32 = m(4.0) as i32;
/// The most trees a settlement hangs lanterns in, the lanterns in one tree, and in all;
/// and the most of its big trees looked over for limbs to hang them from.
const LANTERN_TREES: usize = 6;
const LANTERNS_PER_TREE: usize = 3;
const LANTERNS_MOST: usize = 14;
const LANTERN_LOOKED: usize = 40;
/// How high a lantern's limb may be over the ground under it, in voxels, and how much
/// room is kept clear under the lantern for anyone walking beneath.
const LANTERN_HIGHEST: i32 = m(12.0) as i32;
const LANTERN_CLEAR: i32 = m(2.8) as i32;
/// How far a lantern's limb is out from the trunk, at least, beyond the trunk's own
/// girth: on a branch, not tucked against the trunk.
const LANTERN_OUT: f32 = m(1.2);

/// Lanterns in the big trees of each settlement of the old forest (#203), once the
/// continent is all laid out, its fields worked and its woods logged, so that every tree
/// they hang in is one left standing. In each of the big trees standing in it or by it,
/// the nearest first (but its village tree, which has its ribbons and a festival's
/// lanterns), a few lanterns hang on chains from the undersides of the limbs, the lowest
/// first, each well over anyone walking under it and clear of every tree. They are lit,
/// shining and lighting the ground about them from dusk, as a lit lantern does anywhere.
/// Each is stamped, and recorded in the settlement's layout.
pub(crate) fn hang_lanterns(c: &mut Continent, seed: u32) {
    let ks: Vec<usize> = (0..c.trails.settlements.len()).filter(|&k| c.trails.settlements[k].region == Region::OldGrowth && k < c.trails.layouts.len()).collect();
    if ks.is_empty() {
        return;
    }
    let lib = Library::shared();
    let continent = &*c;
    let hung = crate::trails::build::in_parallel(&ks, |&k| lanterns_for(continent, seed, lib, k));
    for (k, lanterns) in ks.into_iter().zip(hung) {
        for (lamp, drop, voxels, fine) in lanterns {
            c.trails.layouts[k].lanterns.push((lamp, drop));
            c.trails.add_stamp_with(voxels, fine);
        }
    }
}

/// The lanterns settlement `k` of `c` hangs in its trees: where each lamp hangs
/// (continent-local), how many voxels under its limb, and its voxel and parts.
fn lanterns_for(c: &Continent, seed: u32, lib: &Library, k: usize) -> Vec<(IVec3, i32, Vec<(IVec3, Voxel)>, Vec<PlantBox>)> {
    let net = &c.trails;
    let s = &net.settlements[k];
    let origin = (c.desc.mx * MACRO_SIZE, c.desc.mz * MACRO_SIZE);
    let shift = IVec3::new(origin.0, 0, origin.1);
    let centre = Vec2::new(s.x as f32 + 0.5, s.z as f32 + 0.5);
    let reach = s.radius + LANTERNS_BY;
    let r = reach.ceil() as i32;
    let (lx0, lz0, span) = (s.x - r, s.z - r, 2 * r + 1);
    // Everything that grows or lies there as the world has it, the giants, the trees and
    // the bushes under them, and whatever stands outside that reaches into it.
    let margin = features::MAX_REACH + 1;
    let sampler = Sampler::with_network(c, seed, lx0 - 2 * margin, lz0 - 2 * margin, span + 4 * margin, net);
    let (wx0, wz0, wide) = (lx0 - margin, lz0 - margin, span + 2 * margin);
    let trees = features::place_only(seed, lib, &sampler, wx0, wz0, wide, origin, |_| true);
    let away = |p: &Placement| Vec2::new((p.pos.x - origin.0) as f32 + 0.5, (p.pos.z - origin.1) as f32 + 0.5).distance(centre);
    let village = net.village_trees.get(k).copied().flatten();
    let mut big: Vec<&Placement> = trees
        .iter()
        .filter(|p| p.lie.is_none() && !matches!(p.species, Species::Stump | Species::DeadSnag) && lib.get(p.species, p.variant).reach >= LANTERN_TREE)
        .filter(|p| away(p) <= reach && Some(p.pos - shift) != village)
        .collect();
    big.sort_by(|a, b| away(a).total_cmp(&away(b)).then((a.pos.x, a.pos.z).cmp(&(b.pos.x, b.pos.z))));
    big.truncate(LANTERN_LOOKED);
    // Whatever of any tree stands in voxel `q` (continent-local): asking only the trees
    // whose reach takes in the patch of ground it is over.
    const PATCH: i32 = 16;
    let mut patches: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, t) in trees.iter().enumerate() {
        let (r, at) = (lib.get(t.species, t.variant).reach, t.pos - shift);
        for pz in (at.z - r).div_euclid(PATCH)..=(at.z + r).div_euclid(PATCH) {
            for px in (at.x - r).div_euclid(PATCH)..=(at.x + r).div_euclid(PATCH) {
                patches.entry((px, pz)).or_default().push(i);
            }
        }
    }
    let taken = |q: IVec3| patches.get(&(q.x.div_euclid(PATCH), q.z.div_euclid(PATCH))).is_some_and(|near| near.iter().any(|&i| features::model_voxel(lib, &trees[i], q + shift).is_some()));
    // Over a building, a lantern would hang into its roof.
    let built = |x: i32, z: i32| net.plots.iter().any(|p| x >= p.lo.x - 1 && x <= p.hi.x + 1 && z >= p.lo.y - 1 && z <= p.hi.y + 1);
    let mut out: Vec<(IVec3, i32, Vec<(IVec3, Voxel)>, Vec<PlantBox>)> = Vec::new();
    let mut hung = 0;
    for tree in big {
        if hung == LANTERN_TREES || out.len() == LANTERNS_MOST {
            break;
        }
        let at = tree.pos - shift;
        let model = lib.get(tree.species, tree.variant);
        let (offset, girth) = roots::foot(lib, tree.species, tree.variant, tree.turns).map_or((Vec2::splat(1.0), 1.0), |f| (f.0, f.1));
        let trunk = Vec2::new(at.x as f32, at.z as f32) + offset;
        // The undersides of its limbs out from the trunk, low enough to see, the lowest
        // first.
        let mut under: Vec<(f32, IVec3, u32)> = Vec::new();
        for &(p, v) in &model.voxels {
            if !roots::is_bark(v) {
                continue;
            }
            let q = at + rotate(p, tree.turns);
            if Vec2::new(q.x as f32 + 0.5, q.z as f32 + 0.5).distance(trunk) < girth + LANTERN_OUT {
                continue;
            }
            let col = sampler.column(q.x, q.z);
            let g = col.top();
            if col.water_surface().is_some() || q.y - g > LANTERN_HIGHEST || q.y - g < LANTERN_CLEAR + 3 || built(q.x, q.z) || taken(q - IVec3::Y) {
                continue;
            }
            let h = hash3(seed ^ 0x1a4b, q.x + shift.x, q.y, q.z + shift.z);
            under.push(((q.y - g) as f32 + unit(h) * 4.0, q, h));
        }
        under.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1.x, a.1.y, a.1.z).cmp(&(b.1.x, b.1.y, b.1.z))));
        let mut here = 0;
        for (_, q, h) in under {
            if here == LANTERNS_PER_TREE || out.len() == LANTERNS_MOST {
                break;
            }
            if out.iter().any(|(l, ..)| (*l - q).abs().max_element() < 4) {
                continue;
            }
            // The lamp a voxel or two below the limb on its chain, nothing of any tree in
            // the way of either, and under it room to walk, clear of the ground and of
            // anything growing.
            let drop = 2 + (h >> 4) as i32 % 2;
            let lamp = q - IVec3::Y * drop;
            let g = sampler.column(q.x, q.z).top();
            if lamp.y < g + 1 + LANTERN_CLEAR || (lamp.y - LANTERN_CLEAR..q.y).any(|y| taken(IVec3::new(q.x, y, q.z))) {
                continue;
            }
            let (voxels, fine) = public::branch_lantern(lamp, drop, true);
            out.push((lamp, drop, voxels, fine));
            here += 1;
        }
        hung += (here > 0) as usize;
    }
    out
}

/// How far continent-local `p` is from the columns `lo..=hi`, in voxels.
fn gap(p: Vec2, lo: IVec2, hi: IVec2) -> f32 {
    let (lo, hi) = (lo.as_vec2(), hi.as_vec2() + 1.0);
    let d = (lo - p).max(p - hi).max(Vec2::ZERO);
    d.length()
}

/// The tree a village plants at continent-local `at`, whose crown should keep within
/// `room` voxels of its trunk: of the country's biggest kind, in the form that keeps
/// within it, or the smallest if none does, turned as the seed has it.
fn plant(c: &Continent, seed: u32, net: &Network, lib: &Library, at: Vec2, room: f32) -> Option<features::Planted> {
    let (x, z) = (at.x.floor() as i32, at.y.floor() as i32);
    let col = Sampler::with_network(c, seed, x, z, 1, net).column(x, z);
    let salt = hash2(seed ^ 0x9a17, x, z);
    let species = features::village_species(col.biome, unit(salt))?;
    let n = species.variants();
    let first = (salt >> 8) as usize % n;
    let reach = |v: usize| lib.get(species, v).reach as f32;
    let variant = (0..n).map(|i| (first + i) % n).find(|&v| reach(v) <= room + m(1.0)).unwrap_or_else(|| (0..n).min_by(|&a, &b| reach(a).total_cmp(&reach(b))).unwrap_or(0));
    Some(features::Planted { x, z, species, variant, turns: (salt >> 20) % 4 })
}

/// How far from a village's middle its tree may stand.
pub const REACH: f32 = m(400.0);
/// Ribbons on the tree of a village just founded, and of the oldest.
const RIBBONS_YOUNG: f32 = 4.0;
const RIBBONS_ANCIENT: f32 = 20.0;
/// Highest over the ground below that a ribbon is tied, in voxels: as high as someone can
/// reach from a friend's shoulders, or throw a weighted end over a limb.
const TIE_HIGHEST: i32 = m(8.0) as i32;
/// Where a tree has nothing that low to tie to, ribbons go round the trunk at about head
/// height instead, this far over its own ground.
const GIRDLE: i32 = m(2.0) as i32;
/// Lowest a ribbon's free end hangs over the ground, in cells: clear of a grown head.
const END_CLEAR: i32 = m(1.2) as i32 * CELLS;
/// The most spare places under a tree's limbs kept for a festival (#207), and the room
/// a lantern hung at one needs below it, in cells.
const SPARE: usize = 12;
const LANTERN_ROOM: i32 = 12;
/// How long a ribbon tied on the tree hangs, in cells, from the shortest to the longest.
const RIBBON_SHORTEST: i32 = 4;
const RIBBON_LONG: i32 = 7;
/// The longest the fresh ribbon tied beside each at a festival hangs, in cells (see
/// [`fresh`]); `villagers::dress` in the game draws it.
pub const FRESH_LONGEST: i32 = 5;
/// The colours the ribbons are dyed: madder red, woad blue, weld yellow, and undyed.
const DYES: [Voxel; 4] = [mat::CLOTH_RED, mat::CLOTH_BLUE, mat::CLOTH_YELLOW, mat::CLOTH_PALE];
/// The flowers left in season: each comes and goes with its own months.
const POSIES: [Flower; 7] = [Flower::Primrose, Flower::Bluebell, Flower::Daisy, Flower::Campion, Flower::Buttercup, Flower::Poppy, Flower::Heather];

/// The tree of a village whose middle is at continent-local `core`: the nearest giant
/// within `reach` voxels of it, or if there is none, the tree there with the stoutest
/// trunk (the nearer of two alike). As it stands in the world, roots and all. `net` is
/// the continent's trails and sites as they will be: a tree in a site's clearing is felled,
/// and only one left standing will do. None where nothing grows that near.
///
/// It reads the ground over the whole square, a few tens of milliseconds: for building a
/// continent, not for every frame.
pub fn village_tree(c: &Continent, seed: u32, net: &Network, lib: &Library, core: Vec2, reach: f32) -> Option<Placement> {
    let origin = (c.desc.mx * MACRO_SIZE, c.desc.mz * MACRO_SIZE);
    let r = reach.ceil() as i32;
    let (lx0, lz0, span) = (core.x.floor() as i32 - r, core.y.floor() as i32 - r, 2 * r + 1);
    let margin = features::MAX_REACH + 1;
    let sampler = Sampler::with_network(c, seed, lx0 - margin, lz0 - margin, span + 2 * margin, net);
    let away = |p: &Placement| Vec2::new((p.pos.x - origin.0) as f32 + 0.5, (p.pos.z - origin.1) as f32 + 0.5).distance(core);
    // Ties go the same way every time.
    let nearer = |a: &Placement, b: &Placement| away(a).total_cmp(&away(b)).then((a.pos.x, a.pos.z).cmp(&(b.pos.x, b.pos.z)));
    let giants = features::place_giants(seed, lib, &sampler, lx0, lz0, span, origin);
    let chosen = match giants.iter().filter(|p| away(p) <= reach).min_by(|a, b| nearer(a, b)) {
        Some(giant) => *giant,
        None => {
            let trees = features::place_trees(seed, lib, &sampler, lx0, lz0, span, origin);
            let living = trees.iter().filter(|p| away(p) <= reach && p.lie.is_none() && !matches!(p.species, Species::Stump | Species::DeadSnag));
            let girth = |p: &Placement| roots::foot(lib, p.species, p.variant, p.turns).map_or(0.0, |f| f.1);
            *living.max_by(|a, b| girth(a).total_cmp(&girth(b)).then(nearer(b, a)))?
        }
    };
    // As the world has it, with the roots that the quick placing leaves out.
    let (lx, lz) = (chosen.pos.x - origin.0, chosen.pos.z - origin.1);
    let sampler = Sampler::with_network(c, seed, lx - margin, lz - margin, 2 * margin + 1, net);
    features::place(seed, lib, &sampler, lx, lz, 1, origin).into_iter().find(|p| p.pos == chosen.pos && p.species == chosen.species)
}

/// The ground trodden bare round a village tree: a path round the trunk a little way out,
/// and at the foot, where people kneel to leave things, bare in patches. Continent-local,
/// in voxels. The trunk and the roots flaring from it are never worn.
#[derive(Clone, Copy, Debug)]
pub struct WornRing {
    /// The middle of the trunk.
    pub x: f32,
    pub z: f32,
    /// Out to here from the middle is the trunk and its flaring foot.
    pub trunk: f32,
    /// Out to here the foot is worn in patches.
    pub foot: f32,
    /// The path round goes this far out.
    pub ring: f32,
    /// How trodden it is, 0 (hardly) to 1 (bare all the way round).
    pub wear: f32,
}

impl WornRing {
    /// Whether the ground at continent-local column `(lx, lz)`, whose middle is `p`, is
    /// worn bare. Patchy where little used, ragged at the edges, as a site's pad is.
    pub fn worn(&self, seed: u32, p: Vec2, lx: i32, lz: i32) -> bool {
        let r = (p - Vec2::new(self.x, self.z)).length();
        if r < self.trunk || r > self.reach() {
            return false;
        }
        let ragged = (unit(hash2(seed ^ 0x3018, lx, lz)) - 0.5) * m(0.5);
        let patch = perlin2(seed ^ 0x3017, p.x as f64 / m(2.4) as f64, p.y as f64 / m(2.4) as f64) * 0.5 + 0.5;
        let half = m(0.3) + m(0.45) * self.wear + ragged;
        if (r - self.ring).abs() < half {
            return patch <= 0.35 + self.wear;
        }
        r < self.foot + ragged && patch <= 0.1 + 0.3 * self.wear
    }

    /// As a trail's wear, if the ring wears column `(lx, lz)` (middle `p`), whose cover
    /// was `under` and the land's slope there `slope`: worn as a well-used footpath is,
    /// into whatever ground it was. Only land, banks and scree wear. For the surface to
    /// set in place of the column's own, with its cover made [`Cover::Trail`], as it does
    /// for a pad's worn ground.
    pub fn wear(&self, seed: u32, p: Vec2, lx: i32, lz: i32, under: Cover, slope: f32) -> Option<Worn> {
        if !matches!(under, Cover::Land | Cover::Bank | Cover::Scree) || !self.worn(seed, p, lx, lz) {
            return None;
        }
        let half_width = m(0.6);
        Some(Worn { under, slope, half_width, offset: half_width * 0.5, dir: Vec2::X, point: hash2(seed ^ 0x7a12, lx, lz), grain: crate::trails::tread::grain(seed, p) })
    }

    /// Furthest from the middle of the trunk that it wears anything.
    pub fn reach(&self) -> f32 {
        self.ring + m(1.0)
    }
}

/// What a village has added to its tree.
pub struct Dressing {
    /// Offerings among the roots and ribbons in the branches: fine parts in continent-local
    /// cells of 1/[`CELLS`] voxel, to stamp as a stamp's fine parts are.
    pub fine: Vec<PlantBox>,
    /// The ground trodden bare round it.
    pub ring: WornRing,
    /// Where each ribbon is tied: the corner of its top cell, continent-local cells.
    pub knots: Vec<IVec3>,
    /// Where more could be tied or hung on a festival (#207), as `knots` are, with room
    /// below each for a lantern: the next lowest places under its limbs, apart from the
    /// ribbons and from one another. Nothing is built at them.
    pub spare: Vec<IVec3>,
}

impl Dressing {
    /// The fine parts as a stamp of their own, with its bounds.
    pub fn stamp(&self) -> Stamp {
        let cells = IVec3::splat(CELLS);
        let (mut lo, mut hi) = (IVec3::splat(i32::MAX), IVec3::splat(i32::MIN));
        for b in &self.fine {
            lo = lo.min(IVec3::from_array(b.lo).div_euclid(cells));
            hi = hi.max((IVec3::from_array(b.hi) - 1).div_euclid(cells));
        }
        Stamp { lo, hi, voxels: Vec::new(), fine: self.fine.clone(), tag: None }
    }
}

/// [`dress`] for a tree on continent `c`, reading its ground, trails and sites (`net`) and
/// taking the colours of the country it stands in.
pub fn dress_at(c: &Continent, seed: u32, net: &Network, lib: &Library, tree: &Placement, age: f32) -> Dressing {
    let origin = (c.desc.mx * MACRO_SIZE, c.desc.mz * MACRO_SIZE);
    let (lx, lz) = (tree.pos.x - origin.0, tree.pos.z - origin.1);
    let r = tree.reach(lib) + 2;
    let sampler = Sampler::with_network(c, seed, lx - r, lz - r, 2 * r + 1, net);
    let biome = sampler.column(lx, lz).biome;
    let palette = Palette::at(seed, biome, tree.pos.x, tree.pos.y, tree.pos.z);
    // The same columns are asked about many times over.
    let known: RefCell<HashMap<(i32, i32), Option<i32>>> = RefCell::default();
    let ground = |x: i32, z: i32| {
        *known.borrow_mut().entry((x, z)).or_insert_with(|| {
            let col = sampler.column(x, z);
            col.water_surface().is_none().then_some(col.top())
        })
    };
    dress(lib, tree, origin, ground, &palette, age, seed)
}

/// What a village `age` old (0 just founded, 1 as old as any) has added to its tree,
/// `tree`, placed in the world as [`village_tree`] gives it; `origin` is where its
/// continent starts, in world voxels, and `ground` the top of the ground at a
/// continent-local column, or None over water. The offerings take their stone from
/// `palette`. More ribbons the older the village, from four to about twenty, and more
/// offerings, and the path round is the more worn.
pub fn dress(lib: &Library, tree: &Placement, origin: (i32, i32), ground: impl Fn(i32, i32) -> Option<i32>, palette: &Palette, age: f32, seed: u32) -> Dressing {
    let age = age.clamp(0.0, 1.0);
    let shift = IVec3::new(origin.0, 0, origin.1);
    let at = tree.pos - shift;
    let salt = hash3(seed ^ 0x7ee0, tree.pos.x, tree.pos.y, tree.pos.z);
    // The trunk, and its foot with whatever flares from it.
    let (offset, radius) = roots::foot(lib, tree.species, tree.variant, tree.turns).map_or((Vec2::splat(1.0), 1.0), |f| (f.0, f.1));
    let centre = Vec2::new(at.x as f32, at.z as f32) + offset;
    let foot = tree.roots.and_then(|r| r.collar()).map_or(radius + 0.5, |c| c.1);
    // Everything of the tree, model and roots, in continent-local voxels.
    let mut rooted = HashSet::new();
    if let Some(r) = &tree.roots {
        r.voxels(tree.pos, |q, _| {
            rooted.insert(q - shift);
        });
    }
    let model = |q: IVec3| features::model_voxel(lib, tree, q + shift);
    let taken = |q: IVec3| rooted.contains(&q) || model(q).is_some();

    let wear = 0.35 + 0.65 * age;
    let ring = WornRing { x: centre.x, z: centre.y, trunk: foot, foot: foot + m(1.2), ring: foot + m(2.2), wear };
    let mut fine = Vec::new();
    offerings(&ring, at.y - 1, &ground, &taken, palette, age, seed, salt, &mut fine);
    let (knots, spare) = ribbons(lib, tree, shift, &ground, &taken, centre, radius, age, salt, &mut fine);
    Dressing { fine, ring, knots, spare }
}

/// Where the fresh ribbon of a festival is tied beside the one at `knot` (as
/// [`Dressing::knots`] has it): the corner of its top cell at its low x and low z side,
/// and whether it runs two cells along z rather than along x. It hangs up to
/// [`FRESH_LONGEST`] cells, a cell clear of the old one, parallel to it, and as clear of
/// the tree, which [`dress`] left room for.
///
/// Where it goes is read from the knot itself. Each ribbon is two cells across, its low
/// side a cell or two cells into its voxel (1 or 2 of [`CELLS`]), and one thick at the
/// edge of its voxel (0 or 3). Under a limb it is at the low edge (0), with a cell of
/// room and then the fresh one beyond. Round a trunk it is across at 2: at 3 the fresh
/// one goes between it and the bark, at 0 likewise from the other side, and the fresh
/// one hangs from under the band that ties the old one in to the bark.
pub fn fresh(knot: IVec3) -> (IVec3, bool) {
    let (x, z) = (knot.x.rem_euclid(CELLS), knot.z.rem_euclid(CELLS));
    // The thin way is the one at an edge of the voxel.
    let along_z = matches!(x, 0 | 3) && !matches!(z, 0 | 3);
    let (thin, across) = if along_z { (x, z) } else { (z, x) };
    let step = if thin == 0 { 2 } else { -2 };
    let girdle = across == 2;
    let by = if along_z { IVec3::new(step, 0, 0) } else { IVec3::new(0, 0, step) };
    (knot + by - IVec3::Y * girdle as i32, along_z)
}

/// Lays the offerings at the foot of the tree, on the trodden ground between its roots:
/// bowls of grain or berries, candles burnt down, little carved figures, stones piled one
/// on another, and flowers in season.
#[allow(clippy::too_many_arguments)]
fn offerings(
    ring: &WornRing,
    base: i32,
    ground: &impl Fn(i32, i32) -> Option<i32>,
    taken: &impl Fn(IVec3) -> bool,
    palette: &Palette,
    age: f32,
    seed: u32,
    salt: u32,
    out: &mut Vec<PlantBox>,
) {
    let want = (3.0 + 13.0 * age).round() as usize;
    let centre = Vec2::new(ring.x, ring.z);
    let r = ring.foot.ceil() as i32 + 1;
    // Worn columns just outside the trunk's foot, standing clear, nestled against a root
    // or the foot itself first.
    let mut spots = Vec::new();
    for z in centre.y.floor() as i32 - r..=centre.y.floor() as i32 + r {
        for x in centre.x.floor() as i32 - r..=centre.x.floor() as i32 + r {
            let p = Vec2::new(x as f32 + 0.5, z as f32 + 0.5);
            let Some(g) = ground(x, z) else { continue };
            if (g - base).abs() > 3 || !ring.worn(seed, p, x, z) || p.distance(centre) > ring.foot + 1.0 {
                continue;
            }
            if taken(IVec3::new(x, g + 1, z)) || taken(IVec3::new(x, g + 2, z)) {
                continue;
            }
            let nestled = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dz)| taken(IVec3::new(x + dx, g + 1, z + dz)));
            let roll = unit(hash3(salt ^ 0x0ffe, x, g, z));
            spots.push((roll - nestled as u8 as f32, x, g, z));
        }
    }
    spots.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut laid: Vec<(i32, i32)> = Vec::new();
    for &(_, x, g, z) in &spots {
        if laid.len() == want {
            break;
        }
        // A little apart, so each can be seen for what it is.
        if laid.iter().any(|&(lx, lz)| (lx - x).abs() < 2 && (lz - z).abs() < 2) {
            continue;
        }
        laid.push((x, z));
        let h = hash3(salt ^ 0x0ff1, x, g, z);
        let corner = IVec3::new(x, g + 1, z) * CELLS;
        offering(h, corner, palette, out);
    }
}

/// One offering, its lowest corner at `corner` (cells) on the ground: which, and how it
/// lies, from the hash `h`. Each fits within its column, a voxel square.
fn offering(h: u32, corner: IVec3, palette: &Palette, out: &mut Vec<PlantBox>) {
    // Turned a quarter or not, and set anywhere in the column it fits.
    let turned = h & 0x100 != 0;
    let mut parts: Vec<([i32; 3], [i32; 3], Voxel, u8)> = Vec::new();
    let mut part = |lo: [i32; 3], hi: [i32; 3], v: Voxel| parts.push((lo, hi, v, 0));
    match h % 10 {
        // A bowl of grain, berries or honey.
        0 | 1 => {
            part([0, 0, 0], [3, 1, 3], mat::CLAY);
            part([0, 1, 0], [3, 2, 1], mat::CLAY);
            part([0, 1, 2], [3, 2, 3], mat::CLAY);
            part([0, 1, 1], [1, 2, 2], mat::CLAY);
            part([2, 1, 1], [3, 2, 2], mat::CLAY);
            let filling = [mat::TUFT_STRAW, mat::HOLLY_BERRY, mat::BLOOM_GOLD][(h >> 4) as usize % 3];
            part([1, 1, 1], [2, 2, 2], filling);
        }
        // Candles burnt down to different lengths, their wicks black: lit for a night's
        // vigil, not left burning.
        2..=4 => {
            for (k, (x, z)) in [(0, 0), (2, 1), (1, 3)].into_iter().enumerate().take(1 + (h >> 4) as usize % 3) {
                let tall = 2 + (h >> (8 + k)) as i32 % 2;
                part([x, 0, z], [x + 1, tall, z + 1], mat::CLOTH_PALE);
                part([x, tall, z], [x + 1, tall + 1, z + 1], mat::CHARCOAL);
            }
        }
        // A little carved figure, arms out.
        5 | 6 => {
            let wood = if h & 0x40 != 0 { mat::PLANK_PALE } else { mat::PLANK };
            part([0, 0, 0], [3, 2, 2], wood);
            part([0, 2, 0], [3, 3, 1], wood);
            part([1, 3, 0], [2, 4, 1], wood);
        }
        // Stones piled one on another, each a little smaller and set a little off.
        7 | 8 => {
            part([0, 0, 0], [3, 1, 3], palette.stone);
            part([1, 1, 0], [3, 2, 2], palette.stone_dark);
            part([1, 2, 1], [2, 3, 2], palette.stone);
            if h & 0x80 != 0 {
                part([1, 3, 1], [2, 4, 2], palette.stone_dark);
            }
        }
        // A posy laid down, there only while its flower is out.
        _ => {
            let flower = POSIES[(h >> 4) as usize % POSIES.len()];
            let season = flower.bloom_code();
            parts.push(([0, 0, 1], [3, 1, 2], mat::STEM, season));
            parts.push(([3, 0, 0], [4, 1, 3], flower.petals(), season));
            parts.push(([2, 0, 0], [3, 1, 1], flower.petals(), season));
        }
    }
    let (w, d) = parts.iter().fold((0, 0), |(w, d), p| (w.max(p.1[0]), d.max(p.1[2])));
    let (w, d) = if turned { (d, w) } else { (w, d) };
    let shift = IVec3::new((h >> 12) as i32 % (CELLS - w + 1), 0, (h >> 16) as i32 % (CELLS - d + 1));
    for (lo, hi, voxel, season) in parts {
        let (mut lo, mut hi) = (IVec3::from_array(lo), IVec3::from_array(hi));
        if turned {
            (lo, hi) = (IVec3::new(lo.z, lo.y, lo.x), IVec3::new(hi.z, hi.y, hi.x));
        }
        let (lo, hi) = (corner + shift + lo, corner + shift + hi);
        out.push(PlantBox { lo: lo.to_array(), hi: hi.to_array(), voxel, sway_lo: false, sway_hi: false, thin: 0, season, flap: 0 });
    }
}

/// Ties the ribbons on: each from the underside of a limb of the tree's own model, the
/// lowest there are, never two side by side, in the four dyes. A tree with no limb low
/// enough has them tied round its trunk instead, hanging down the bark. Returns where each
/// is tied, and the spare places under the limbs left over (see [`Dressing::spare`]).
#[allow(clippy::too_many_arguments)]
fn ribbons(
    lib: &Library,
    tree: &Placement,
    shift: IVec3,
    ground: &impl Fn(i32, i32) -> Option<i32>,
    taken: &impl Fn(IVec3) -> bool,
    centre: Vec2,
    radius: f32,
    age: f32,
    salt: u32,
    out: &mut Vec<PlantBox>,
) -> (Vec<IVec3>, Vec<IVec3>) {
    let want = (RIBBONS_YOUNG + (RIBBONS_ANCIENT - RIBBONS_YOUNG) * age).round() as usize;
    let t = lib.get(tree.species, tree.variant);
    let at = tree.pos - shift;
    // How many cells a ribbon tied at the corner of cell `knot` can hang, its column clear
    // of the tree all the way down and its end clear of the ground.
    let room = |knot: IVec3| -> i32 {
        let (vx, vz) = (knot.x.div_euclid(CELLS), knot.z.div_euclid(CELLS));
        let Some(g) = ground(vx, vz) else { return 0 };
        let lowest = (g + 1) * CELLS + END_CLEAR;
        let mut y = knot.y.div_euclid(CELLS) - 1;
        while y * CELLS >= lowest && !taken(IVec3::new(vx, y, vz)) {
            y -= 1;
        }
        (knot.y - lowest).min((knot.y.div_euclid(CELLS) - 1 - y) * CELLS)
    };

    // Under the limbs: wood with air under it, out from the trunk, low enough to reach.
    let mut under = Vec::new();
    for &(p, v) in &t.voxels {
        if !roots::is_bark(v) {
            continue;
        }
        let q = at + rotate(p, tree.turns);
        if Vec2::new(q.x as f32 + 0.5, q.z as f32 + 0.5).distance(centre) < radius + 2.0 || taken(q - IVec3::Y) {
            continue;
        }
        let Some(g) = ground(q.x, q.z) else { continue };
        if q.y - g > TIE_HIGHEST {
            continue;
        }
        let h = hash3(salt ^ 0x41b0, q.x, q.y, q.z);
        under.push(((q.y - g) as f32 + unit(h) * 6.0, q, h));
    }
    under.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1.x, a.1.y, a.1.z).cmp(&(b.1.x, b.1.y, b.1.z))));
    // Whether the voxels by a ribbon hanging in column `(vx, vz)` from `top` (a voxel
    // level) down `cells` are all clear of the tree: its own, and those `about` it that
    // it or the fresh one beside it comes within a cell of. A ribbon leans out downwind a
    // little, so it is kept a cell from bark and leaves, never against them or through
    // them (#207).
    let clear = |vx: i32, vz: i32, top: i32, cells: i32, about: [IVec3; 3]| {
        let bottom = (top * CELLS - cells).div_euclid(CELLS);
        (bottom..top).all(|y| about.iter().all(|&d| !taken(IVec3::new(vx, y, vz) + d)))
    };
    let mut knots: Vec<IVec3> = Vec::new();
    // What the ribbons tied so far and their fresh ones take, low and high corners in
    // cells: each new pair is kept a cell clear of them all.
    let mut held: Vec<(IVec3, IVec3)> = Vec::new();
    // Ties one on at `knot`, two cells wide along z if `along_z`: a short strip of a few
    // cells, a hand or two long, so it reads as tied cloth at the grid of the world
    // rather than a long sheet streaming, and stiff, one flat piece leaning out a little
    // in the wind rather than bending (#207, #215). There must be room below for the fresh ribbon tied
    // beside it at a festival too (see [`fresh`]).
    let tie = |knot: IVec3, along_z: bool, h: u32, about: [IVec3; 3], out: &mut Vec<PlantBox>, knots: &mut Vec<IVec3>, held: &mut Vec<(IVec3, IVec3)>| {
        let room = room(knot);
        if room < FRESH_LONGEST + 1 {
            return false;
        }
        let length = (RIBBON_SHORTEST + (h >> 8) as i32 % (RIBBON_LONG - RIBBON_SHORTEST + 1)).min(room);
        let v = knot.div_euclid(IVec3::splat(CELLS));
        if !clear(v.x, v.z, knot.y.div_euclid(CELLS), length.max(FRESH_LONGEST + 1), about) {
            return false;
        }
        let wide = if along_z { IVec3::new(1, 0, 2) } else { IVec3::new(2, 0, 1) };
        let new = fresh(knot).0;
        let pair = [(knot - IVec3::Y * length, knot + wide), (new - IVec3::Y * FRESH_LONGEST, new + wide)];
        let near = |(a, b): (IVec3, IVec3), (c, d): (IVec3, IVec3)| (0..3).all(|i| c[i] <= b[i] && a[i] <= d[i]);
        if pair.iter().any(|&p| held.iter().any(|&q| near(p, q))) {
            return false;
        }
        held.extend(pair);
        let dye = DYES[(h >> 4) as usize % DYES.len()];
        out.extend(cloth::hanging(knot, 2, length, along_z, |_, _| Some(dye)));
        knots.push(knot);
        true
    };
    for &(_, q, h) in &under {
        if knots.len() == want {
            break;
        }
        // Two cells wide along x or z under the middle of the voxel, a cell in from its
        // sides, at the side of it that leaves room for the fresh ribbon beside it.
        let along_z = h & 1 != 0;
        let knot = if along_z { IVec3::new(q.x * CELLS, q.y * CELLS, q.z * CELLS + 1) } else { IVec3::new(q.x * CELLS + 1, q.y * CELLS, q.z * CELLS) };
        let thin = if along_z { IVec3::X } else { IVec3::Z };
        tie(knot, along_z, h, [IVec3::ZERO, thin, -thin], out, &mut knots, &mut held);
    }
    if !knots.is_empty() {
        // The places left under the limbs, for a festival's lanterns: room for one to
        // hang below each, the lowest first, never beside a ribbon or another.
        let apart = |k: IVec3, q: IVec3| (k.div_euclid(IVec3::splat(CELLS)) - q).as_vec3().length() < 1.5;
        let mut spare: Vec<IVec3> = Vec::new();
        for &(_, q, _) in &under {
            if spare.len() == SPARE {
                break;
            }
            if knots.iter().chain(&spare).any(|&k| apart(k, q)) {
                continue;
            }
            let knot = IVec3::new(q.x * CELLS + CELLS / 2, q.y * CELLS, q.z * CELLS + CELLS / 2);
            if room(knot) >= LANTERN_ROOM {
                spare.push(knot);
            }
        }
        return (knots, spare);
    }

    // Round the trunk: from each side in turn, walk in to the bark at about head height and
    // tie on there, the ribbon flat against it.
    let g = at.y - 1;
    let y = g + GIRDLE;
    let sides = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
    for k in 0..want {
        let out_dir = sides[k % 4];
        let across = IVec3::new(out_dir.z, 0, out_dir.x);
        let off = [0, -1, 1][(k / 4) % 3] * (radius * 0.5).round() as i32;
        let from = IVec3::new(centre.x.floor() as i32, y, centre.y.floor() as i32) + across * off;
        let Some(d) = (0..16).rev().find(|&d| roots::is_bark(features::model_voxel(lib, tree, from + out_dir * d + shift).unwrap_or(voxel::AIR))) else {
            continue;
        };
        let face = from + out_dir * d;
        let hung = face + out_dir;
        if taken(hung) || taken(hung + IVec3::Y) || knots.iter().any(|k| k.div_euclid(IVec3::splat(CELLS)) == hung) {
            continue;
        }
        // In the voxel out from the bark, a cell clear of it and of the fresh ribbon that
        // goes between at a festival (see [`fresh`]): the old one the furthest out, on the
        // two cells across at the high side, and a band of the same cloth tied from it in
        // to the bark at the top.
        let thin = |c: i32, o: i32| if o > 0 { (c + 1) * CELLS + CELLS - 1 } else if o < 0 { (c - 1) * CELLS } else { c * CELLS + 2 };
        let knot = IVec3::new(thin(face.x, out_dir.x), (y + 1) * CELLS, thin(face.z, out_dir.z));
        let h = hash3(salt ^ 0x41b1, knot.x, knot.y, knot.z);
        let along_z = out_dir.x != 0;
        let before = out.len();
        let across = if along_z { IVec3::Z } else { IVec3::X };
        if tie(knot, along_z, h, [IVec3::ZERO, across, out_dir], out, &mut knots, &mut held) {
            // Along the out axis from the bark to the ribbon, the cells across it, the
            // top cell down.
            let (axis, across) = (out_dir.abs(), if along_z { IVec3::Z } else { IVec3::X });
            let from = if out_dir.x + out_dir.z > 0 { 1 - CELLS } else { 1 };
            let (lo, hi) = (knot - IVec3::Y + axis * from, knot + axis * (from + CELLS - 1) + across * 2);
            let band = PlantBox { lo: lo.to_array(), hi: hi.to_array(), flap: 1, season: 0, ..out[before] };
            out.push(band);
        }
    }
    (knots, Vec::new())
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;
    use crate::{continent::Continent, world::GameWorld};

    fn world() -> &'static GameWorld {
        static WORLD: OnceLock<GameWorld> = OnceLock::new();
        WORLD.get_or_init(|| GameWorld::new(1))
    }

    /// The village tree for a village by the elder oak in the grassland east of the start.
    fn tree() -> Placement {
        let w = world();
        let c = w.continent(0, 0);
        village_tree(&c, w.seed(), &c.trails, w.library(), Vec2::new(49300.0, 31800.0), REACH).expect("a tree near")
    }

    #[test]
    fn the_village_tree_is_the_nearest_giant_and_stands_in_the_world() {
        let w = world();
        let c = w.continent(0, 0);
        let p = tree();
        assert!(matches!(p.species, Species::ElderOak | Species::Redwood | Species::Kapok | Species::Baobab | Species::TallPine), "{:?}", p.species);
        assert!(Vec2::new(p.pos.x as f32, p.pos.z as f32).distance(Vec2::new(49300.0, 31800.0)) <= REACH);
        // Asked again, the same tree, roots and all.
        let again = tree();
        assert_eq!((again.pos, again.species, again.variant, again.turns), (p.pos, p.species, p.variant, p.turns));
        assert!(p.roots.is_some_and(|r| r.flared()), "a giant's foot flares");
        // It stands in the world where it was found.
        let out = w.generate_column_bare(p.pos.x.div_euclid(voxel::CHUNK), p.pos.z.div_euclid(voxel::CHUNK));
        assert!(out.trees.iter().any(|q| q.pos == p.pos && q.species == p.species), "the tree is not in the world");
        // No giant stands nearer the village's middle.
        let near = village_tree(&c, w.seed(), &c.trails, w.library(), Vec2::new(p.pos.x as f32, p.pos.z as f32), m(2.0));
        assert_eq!(near.map(|q| q.pos), Some(p.pos));
    }

    #[test]
    fn a_village_dresses_its_tree_more_the_older_it_is_and_the_same_every_time() {
        let w = world();
        let c = w.continent(0, 0);
        let p = tree();
        let young = dress_at(&c, w.seed(), &c.trails, w.library(), &p, 0.0);
        let old = dress_at(&c, w.seed(), &c.trails, w.library(), &p, 1.0);
        let again = dress_at(&c, w.seed(), &c.trails, w.library(), &p, 1.0);
        let parts = |d: &Dressing| d.fine.iter().map(|b| (b.lo, b.hi, b.voxel, b.season, b.flap)).collect::<Vec<_>>();
        assert_eq!(parts(&old), parts(&again));
        assert_eq!(old.knots, again.knots);
        assert!((3..=5).contains(&young.knots.len()), "{} ribbons on a young village's tree", young.knots.len());
        assert!(old.knots.len() >= 16, "only {} ribbons on an ancient village's tree", old.knots.len());
        assert!(old.fine.len() > young.fine.len());
        // Every dye is there on the old tree.
        for dye in DYES {
            assert!(old.fine.iter().any(|b| b.voxel == dye), "no ribbon dyed {dye:?}");
        }
        // Flowers come and go with their months; nothing else does.
        assert!(old.fine.iter().all(|b| b.season == 0 || b.cloth() != voxel::mesh::Cloth::None || POSIES.iter().any(|f| f.bloom_code() == b.season)));
    }

    #[test]
    fn ribbons_hang_from_the_wood_of_the_tree_and_nothing_floats() {
        let w = world();
        let c = w.continent(0, 0);
        let lib = w.library();
        let p = tree();
        let d = dress_at(&c, w.seed(), &c.trails, lib, &p, 1.0);
        let cells = IVec3::splat(CELLS);
        let wood = |q: IVec3| features::model_voxel(lib, &p, q).is_some_and(roots::is_bark);
        let mut rooted = HashSet::new();
        if let Some(r) = &p.roots {
            r.voxels(p.pos, |q, _| {
                rooted.insert(q);
            });
        }
        // Each knot is tied to the underside of a limb of the tree's own model, or round
        // its trunk, against the bark.
        for k in &d.knots {
            let over = k.div_euclid(cells);
            let beside = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].iter().any(|&s| wood((*k - IVec3::Y + s).div_euclid(cells)));
            assert!(wood(over) || beside, "the ribbon tied at {k} hangs from nothing");
        }
        assert!(d.knots.iter().all(|k| wood(k.div_euclid(cells))), "an elder oak's ribbons hang from its limbs");
        // Each ribbon hangs in the air, above the ground, from its knot or from the cloth
        // above it.
        let world_column = |x: i32, z: i32| w.column(x, z).top();
        let mut by_cell: HashSet<IVec3> = HashSet::new();
        for b in d.fine.iter().filter(|b| b.cloth() != voxel::mesh::Cloth::None) {
            let lo = IVec3::from_array(b.lo);
            by_cell.insert(lo);
            let v = lo.div_euclid(cells);
            assert!(features::model_voxel(lib, &p, v).is_none() && !rooted.contains(&v), "ribbon inside the tree at {v}");
            assert!(v.y > world_column(v.x, v.z) + 1, "ribbon at {v} touches the ground");
        }
        for b in d.fine.iter().filter(|b| b.cloth() != voxel::mesh::Cloth::None) {
            let top = IVec3::new(b.lo[0], b.hi[1], b.lo[2]);
            assert!(by_cell.contains(&top) || d.knots.iter().any(|k| *k == top), "a ribbon at {:?} hangs from nothing", b.lo);
        }
        // Every offering stands on the ground or on another part of itself, on worn ground,
        // in the clear.
        let offerings: Vec<_> = d.fine.iter().filter(|b| b.cloth() == voxel::mesh::Cloth::None).collect();
        assert!(offerings.len() >= 16, "only {} parts of offerings", offerings.len());
        for b in &offerings {
            let lo = IVec3::from_array(b.lo);
            let v = lo.div_euclid(cells);
            let ground = world_column(v.x, v.z);
            let on_ground = lo.y == (ground + 1) * CELLS;
            let on_part = offerings.iter().any(|o| {
                o.hi[1] == lo.y && o.lo[0] < b.hi[0] && o.hi[0] > b.lo[0] && o.lo[2] < b.hi[2] && o.hi[2] > b.lo[2]
            });
            assert!(on_ground || on_part, "an offering at {lo} floats");
            assert!(features::model_voxel(lib, &p, v).is_none() && !rooted.contains(&v), "an offering inside the tree at {v}");
            assert!(d.ring.worn(w.seed(), Vec2::new(v.x as f32 + 0.5, v.z as f32 + 0.5), v.x, v.z), "an offering at {v} on unworn ground");
        }
    }

    #[test]
    fn ribbons_hang_clear_of_the_tree_and_of_one_another() {
        let w = world();
        let c = w.continent(0, 0);
        let lib = w.library();
        let p = tree();
        let d = dress_at(&c, w.seed(), &c.trails, lib, &p, 1.0);
        let cells = IVec3::splat(CELLS);
        let mut rooted = HashSet::new();
        if let Some(r) = &p.roots {
            r.voxels(p.pos, |q, _| {
                rooted.insert(q);
            });
        }
        let tree_at = |v: IVec3| features::model_voxel(lib, &p, v).is_some() || rooted.contains(&v);
        // Each ribbon, the old one tied on and the fresh one of a festival beside it, as
        // boxes of cells, with the knot it belongs to.
        let mut hung: Vec<(usize, IVec3, IVec3)> = Vec::new();
        for b in d.fine.iter().filter(|b| b.cloth() != voxel::mesh::Cloth::None) {
            let (lo, hi) = (IVec3::from_array(b.lo), IVec3::from_array(b.hi));
            let k = d.knots.iter().position(|k| lo.x >= k.x && lo.z >= k.z && hi.x <= k.x + 2 && hi.z <= k.z + 2 && hi.y <= k.y).expect("a ribbon with no knot");
            hung.push((k, lo, hi));
        }
        for (k, &knot) in d.knots.iter().enumerate() {
            let (top, along_z) = fresh(knot);
            let wide = if along_z { IVec3::new(1, 0, 2) } else { IVec3::new(2, 0, 1) };
            hung.push((k, top - IVec3::Y * FRESH_LONGEST, top + wide));
        }
        for &(k, lo, hi) in &hung {
            // A cell clear of the tree on every side but the top, where it is tied: so it
            // lies against no face of bark or leaves, nor steps into one in the wind.
            let (a, b) = (lo - IVec3::new(1, 1, 1), hi + IVec3::new(1, 0, 1));
            for y in a.y.div_euclid(CELLS)..=(b.y - 1).div_euclid(CELLS) {
                for z in a.z.div_euclid(CELLS)..=(b.z - 1).div_euclid(CELLS) {
                    for x in a.x.div_euclid(CELLS)..=(b.x - 1).div_euclid(CELLS) {
                        assert!(!tree_at(IVec3::new(x, y, z)), "the ribbon at knot {k} ({lo}..{hi}) is within a cell of the tree at {}", IVec3::new(x, y, z));
                    }
                }
            }
            // And a cell clear of every other, never in one plane with it.
            for &(j, l2, h2) in &hung {
                if (j, l2, h2) == (k, lo, hi) || (j == k && (l2.y >= hi.y || lo.y >= h2.y)) {
                    continue;
                }
                let near = (0..3).all(|i| l2[i] < hi[i] + 1 && lo[i] - 1 < h2[i]);
                assert!(!near, "ribbons at knots {k} and {j} touch: {lo}..{hi} and {l2}..{h2}");
            }
        }
        assert!(d.knots.len() >= 16 && d.knots.iter().all(|k| k.div_euclid(cells).y > 0));
    }

    #[test]
    fn the_worn_ring_goes_round_the_trunk_and_never_under_it() {
        let w = world();
        let c = w.continent(0, 0);
        let p = tree();
        let d = dress_at(&c, w.seed(), &c.trails, w.library(), &p, 1.0);
        let ring = d.ring;
        let (cx, cz) = (ring.x.floor() as i32, ring.z.floor() as i32);
        let (mut worn, mut round) = (0, [false; 8]);
        let r = ring.reach().ceil() as i32 + 1;
        for z in cz - r..=cz + r {
            for x in cx - r..=cx + r {
                let q = Vec2::new(x as f32 + 0.5, z as f32 + 0.5);
                let rel = q - Vec2::new(ring.x, ring.z);
                if !ring.worn(w.seed(), q, x, z) {
                    continue;
                }
                assert!(rel.length() >= ring.trunk, "worn inside the trunk at {x},{z}");
                worn += 1;
                if (rel.length() - ring.ring).abs() < 1.0 {
                    round[((rel.y.atan2(rel.x) + std::f32::consts::PI) / std::f32::consts::TAU * 8.0) as usize % 8] = true;
                }
            }
        }
        assert!(worn > 40, "only {worn} columns worn");
        assert!(round.iter().all(|&r| r), "the path does not go all the way round: {round:?}");
        // The tree's own column stays as it was, so the tree is still chosen there.
        let at = Vec2::new(p.pos.x as f32 + 0.5, p.pos.z as f32 + 0.5);
        assert!(!ring.worn(w.seed(), at, p.pos.x, p.pos.z));
    }

    /// The first continent of a small world with villages of the old forest.
    fn old_forest() -> &'static (GameWorld, std::sync::Arc<Continent>) {
        static W: OnceLock<(GameWorld, std::sync::Arc<Continent>)> = OnceLock::new();
        W.get_or_init(|| {
            let w = GameWorld::with_config(2, crate::continent::SimConfig { size: 256 });
            let c = w.continent(0, 0);
            (w, c)
        })
    }

    /// In the old forest, lanterns hang in the big trees of each village (and of most
    /// hamlets: one in a clearing may have no tree with a limb low enough): every one from
    /// the underside of a limb that is there in the world, its chain and lit lamp hanging
    /// in the air under it, well over the ground; the same every time. Nowhere else has
    /// them.
    #[test]
    fn branch_lanterns_hang_under_real_branches() {
        use std::collections::HashMap;

        use voxel::{AIR, CHUNK};

        let (w, c) = old_forest();
        let net = &c.trails;
        let mut made: HashMap<(i32, i32), crate::ColumnOutput> = HashMap::new();
        let mut voxel_at = |q: IVec3| -> Voxel {
            let key = (q.x.div_euclid(CHUNK), q.z.div_euclid(CHUNK));
            let column = made.entry(key).or_insert_with(|| w.generate_column_bare(key.0, key.1));
            let (cy, ly) = (q.y.div_euclid(CHUNK), q.y.rem_euclid(CHUNK));
            column.chunks.iter().find(|(k, _)| *k == cy).map_or(AIR, |(_, ch)| ch.get((q.x - key.0 * CHUNK + 1) as usize, ly as usize + 1, (q.z - key.1 * CHUNK + 1) as usize))
        };
        let (mut villages, mut lit) = (0, 0);
        for (k, s) in net.settlements.iter().enumerate() {
            let l = &net.layouts[k];
            if s.region != Region::OldGrowth {
                assert!(l.lanterns.is_empty(), "a {:?} {:?} hangs lanterns in its trees", s.region, s.kind);
                continue;
            }
            let at = format!("the {:?} at {},{}", s.kind, s.x, s.z);
            assert!(!l.lanterns.is_empty() || s.kind == crate::settlements::Kind::Hamlet, "{at}: no lanterns in its trees");
            villages += 1;
            lit += (!l.lanterns.is_empty()) as usize;
            for &(lamp, drop) in &l.lanterns {
                // Hung from the bark of a limb, its lamp lit, in the air between them.
                let limb = lamp + IVec3::Y * drop;
                assert!(roots::is_bark(voxel_at(limb)), "{at}: the lantern at {lamp} hangs from no branch");
                assert!(Vec2::new(lamp.x as f32, lamp.z as f32).distance(Vec2::new(s.x as f32, s.z as f32)) <= s.radius + LANTERNS_BY + m(8.0), "{at}: a lantern far off at {lamp}");
                assert_eq!(voxel_at(lamp), mat::LANTERN, "{at}: no lit lamp at {lamp}");
                for y in lamp.y + 1..limb.y {
                    assert_eq!(voxel_at(IVec3::new(lamp.x, y, lamp.z)), AIR, "{at}: the chain of the lantern at {lamp} runs through something");
                }
                // Over anyone walking under it.
                for y in lamp.y - LANTERN_CLEAR..lamp.y {
                    assert_eq!(voxel_at(IVec3::new(lamp.x, y, lamp.z)), AIR, "{at}: the lantern at {lamp} hangs too low, {} over something", lamp.y - y);
                }
            }
            println!("{at}: {} lanterns", l.lanterns.len());
        }
        assert!(villages > 0 && lit * 3 >= villages * 2, "lanterns in {lit} of {villages} places of the old forest");
        let again = GameWorld::with_config(2, crate::continent::SimConfig { size: 256 }).continent(0, 0);
        assert!(net.layouts.iter().zip(&again.trails.layouts).all(|(a, b)| a.lanterns == b.lanterns), "lanterns hung differently");
    }
}
