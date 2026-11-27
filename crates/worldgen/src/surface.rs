//! The voxel-resolution surface: turns a continent's coarse simulation grid into ground
//! and water heights for individual voxel columns.
//!
//! Terrain is interpolated from the grid and given fine detail. Rivers are not sampled
//! from the grid at all: they are smooth curves through the drainage network, carved
//! into the terrain, with water levels taken from the simulation's never-rising
//! profile. That is what keeps every stream continuous and flowing downhill at a
//! resolution 32 times finer than the simulation.

use glam::{Vec2, vec2};

pub mod blend;
mod cliff;
mod coast;
mod current;
pub mod overhang;
pub mod sward;
mod ravine;
mod sea_cliff;
mod spring;

pub use spring::Spring;

pub use cliff::{local_rock, strata_height, strata_tilt};

use crate::{
    biome::Biome,
    continent::{Continent, NO_LAKE},
    macro_layout::MACRO_SIZE,
    noise::{fbm2, hash2, perlin2, unit},
    scale::{BLOCK, OLD_VOXEL, m, m64},
    trails::{Pad, TrailPoint},
};

/// Smallest discharge that forms a visible stream.
pub const MIN_RIVER_Q: f32 = 24.0;
/// Line segments each river curve is flattened into for distance queries.
const SEGS: usize = 6;
/// Narrowest channel half-width, so the thinnest brooks are still unbroken water.
const MIN_HALF_WIDTH: f32 = m(0.6);
/// How far, in cells of the 1024 grid, the largest rivers swing sideways to meander.
const SINUOSITY_CELLS: f32 = 4.0;
/// Taken from the distance to a trail's centreline to give the distance to its edge.
const TRAIL_CLEARANCE: f32 = m(1.2);
/// A landmark's pad is terraced where the ground beside it differs from it by more than
/// this; the step lies in a ring this many voxels wide just outside the pad; and within
/// this distance of a trail's edge the trail ramps up to the pad instead.
pub const TERRACE_STEP: f32 = m(0.6);
pub const TERRACE_RING: f32 = 1.5;
const TERRACE_TRAIL_GAP: f32 = m(2.0);
/// Distance from a river channel within which cliffs, waterfalls and small ravines
/// take the river into account, so none of them can dig a valley floor out beside it.
const RIVER_GUARD: f32 = m(80.0);
/// Distance from a river channel within which a cliff's foot must stand clear above
/// the water (fading out over the second half).
const CLIFF_GUARD: f32 = m(48.0);

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What the top of a column is, which decides its material.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cover {
    Land,
    /// Within a step or two of a river channel.
    Bank,
    RiverBed,
    LakeBed,
    Beach,
    SeaFloor,
    /// A trodden path.
    Trail,
    /// Sheer rock face or ledge.
    Cliff,
    /// Loose stone at the foot of a cliff.
    Scree,
    // Coasts (see `coast`), added after the others so existing variants keep their order.
    /// A pebble and cobble beach on an exposed coast.
    Shingle,
    /// Big rounded stones on the most exposed shores and under sea cliffs.
    Boulders,
    /// The wave-cut rock platform at the foot of a sea cliff, partly awash.
    Shelf,
    /// Wind-blown sand heaped up behind a wide beach.
    Dune,
    /// Wet, mossy stone around a spring's pool.
    Spring,
}

#[derive(Clone, Copy, Debug)]
pub struct Column {
    /// Ground height; the top solid voxel is at `floor(ground)`.
    pub ground: f32,
    /// Water surface plane. Water fills the voxels above the ground up to `water - 1`,
    /// so a column holds water only if `ground < water - 1`.
    pub water: Option<i32>,
    pub cover: Cover,
    pub biome: Biome,
    /// 0 = polar, 1 = tropical.
    pub temperature: f32,
    /// Distance to the edge of the nearest river channel (negative inside it), or
    /// `f32::MAX` with no river nearby.
    pub river: f32,
    /// Distance to the edge of the nearest trail or landmark, or `f32::MAX` with none
    /// nearby. Nothing grows where this is small.
    pub clear: f32,
    /// On a trail column, the ground the trail was worn into and where the column lies
    /// on it; `None` everywhere else.
    pub worn: Option<Worn>,
}

/// What a trail column was before the trail, and where it lies on the trail: what its
/// surface is worn from (see `world::trail_surface`).
#[derive(Clone, Copy, Debug)]
pub struct Worn {
    /// The cover the trail was laid over: land, bank, beach, scree or cliff.
    pub under: Cover,
    /// Steepness of the smooth land before the trail levelled it, in voxels of rise per
    /// voxel.
    pub slope: f32,
    /// Half-width the trail is worn to here, in voxels: its traffic, narrowed over high
    /// ground.
    pub half_width: f32,
    /// Distance from the centreline, in voxels.
    pub offset: f32,
    /// Which way the trail runs here (either way along it), as a unit vector.
    pub dir: Vec2,
    /// A hash of the nearest trail point, the same for every column that point owns. The
    /// points lie 0.8 m apart, so the columns nearest each one make a strip across the
    /// trail: a board, a stone, a step.
    pub point: u32,
    /// Noise smooth over a few metres, 0 to 1, by which the tread changes along the way
    /// (see `trails::tread::grain`): stones show where it is low, the wet lies where high.
    pub grain: f32,
}

impl Column {
    pub fn top(&self) -> i32 {
        self.ground.floor() as i32
    }

    /// Water surface plane if this column actually holds water.
    pub fn water_surface(&self) -> Option<i32> {
        self.water.filter(|&k| self.top() < k - 1)
    }
}

/// One smooth stretch of river: a quadratic curve from the midpoint of one network
/// edge, past a node, to the midpoint of the next. Consecutive pieces share endpoints
/// and tangents, so a river is a continuous smooth line however the grid routed it.
pub struct Piece {
    /// The curve flattened into line segments, in continent-local voxels.
    pub pts: [Vec2; SEGS + 1],
    /// Channel width at the start and end.
    w0: f32,
    w1: f32,
    /// Water level at the start, the middle and the end, in simulation units.
    l0: f32,
    l1: f32,
    l2: f32,
    /// Water level just upstream of the start: higher than `l0` where the piece starts
    /// at the foot of a waterfall.
    lip: f32,
    /// Level at the start and the end as though the river had no waterfall there: half
    /// way between the pools above and below one, as at any other node. Only the land
    /// back from the banks follows this, so it falls evenly down the valley past a fall.
    even0: f32,
    even2: f32,
    /// Network nodes the piece starts beside, passes and ends beside.
    nodes: [usize; 3],
    /// Length of the curve in voxels.
    length: f32,
    /// Bounding box grown by the farthest the piece can influence terrain.
    lo: Vec2,
    hi: Vec2,
}

impl Piece {
    fn new(p0: Vec2, p1: Vec2, p2: Vec2, widths: (f32, f32), levels: (f32, f32, f32), lip: f32, nodes: [usize; 3]) -> Self {
        let mut pts = [Vec2::ZERO; SEGS + 1];
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        for (k, pt) in pts.iter_mut().enumerate() {
            let t = k as f32 / SEGS as f32;
            *pt = p0 * ((1.0 - t) * (1.0 - t)) + p1 * (2.0 * (1.0 - t) * t) + p2 * (t * t);
            lo = lo.min(*pt);
            hi = hi.max(*pt);
        }
        let reach = Vec2::splat(reach(widths.0.max(widths.1) * 0.5));
        let length = pts.windows(2).map(|w| (w[1] - w[0]).length()).sum::<f32>().max(1.0);
        Piece {
            pts,
            length,
            w0: widths.0,
            w1: widths.1,
            l0: levels.0,
            l1: levels.1,
            l2: levels.2,
            lip: lip.max(levels.0),
            even0: (levels.0 + lip.max(levels.0)) * 0.5,
            even2: levels.2,
            nodes,
            lo: lo - reach,
            hi: hi + reach,
        }
    }

    /// Distance from `p` to the curve, the curve parameter (0..1) of the nearest point,
    /// and that point.
    fn nearest(&self, p: Vec2) -> (f32, f32, Vec2) {
        let (mut best, mut best_t, mut best_q) = (f32::MAX, 0.0, self.pts[0]);
        for k in 0..SEGS {
            let (a, b) = (self.pts[k], self.pts[k + 1]);
            let ab = b - a;
            let s = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
            let q = a + ab * s;
            let d = (p - q).length_squared();
            if d < best {
                (best, best_t, best_q) = (d, (k as f32 + s) / SEGS as f32, q);
            }
        }
        (best.sqrt(), best_t, best_q)
    }

    /// Whether `p` is within `margin` of the area the piece can touch.
    fn near(&self, p: Vec2, margin: f32) -> bool {
        p.x >= self.lo.x - margin && p.x <= self.hi.x + margin && p.y >= self.lo.y - margin && p.y <= self.hi.y + margin
    }

    /// Channel half-width at curve parameter `t` (0..1).
    pub fn half_width(&self, t: f32) -> f32 {
        ((self.w0 + (self.w1 - self.w0) * t) * 0.5).max(MIN_HALF_WIDTH)
    }

    /// Simulated water level at curve parameter `t`, before pooling.
    pub fn level(&self, t: f32) -> f32 {
        if t < 0.5 {
            self.l0 + (self.l1 - self.l0) * (t * 2.0)
        } else {
            self.l1 + (self.l2 - self.l1) * (t * 2.0 - 1.0)
        }
    }

    /// Simulated water level a distance `back` (voxels) upstream of curve parameter `t`.
    /// Above the start of the piece that is the level at the top of any waterfall there.
    fn level_above(&self, t: f32, back: f32) -> f32 {
        let u = t - back / self.length;
        if u < 0.0 { self.lip } else { self.level(u) }
    }

    /// [`Self::level_above`] as though the river had no waterfall at either end of the
    /// piece (see `even0`): the same everywhere else.
    fn even_level_above(&self, t: f32, back: f32) -> f32 {
        let u = t - back / self.length;
        if u < 0.0 {
            self.even0
        } else if u < 0.5 {
            self.even0 + (self.l1 - self.even0) * (u * 2.0)
        } else {
            self.l1 + (self.even2 - self.l1) * (u * 2.0 - 1.0)
        }
    }

    /// Height of the waterfall at the start of the piece, in simulation units.
    fn plunge(&self) -> f32 {
        self.lip - self.l0
    }
}

/// How far from the channel edge a river's banks are reshaped.
fn bank_width(half_width: f32) -> f32 {
    m(2.4) + 2.0 * half_width
}

/// Widest a bank is laid back to, however far the land stands above the water.
const BANK_MAX: f32 = m(20.0);

/// How far from the channel edge the bank reaches where the land stands `rise` voxels
/// above (or below) the bank top: wide enough that the bank slopes gently, about one in
/// three, rather than standing as a wall of bare rock beside the water.
fn bank_reach(half_width: f32, rise: f32) -> f32 {
    bank_width(half_width).max(rise.abs() * 2.6).min(BANK_MAX.max(bank_width(half_width)))
}

/// Farthest from its centreline a river touches the terrain.
fn reach(half_width: f32) -> f32 {
    let hw = half_width.max(MIN_HALF_WIDTH);
    hw + bank_width(hw).max(BANK_MAX) + m(0.8)
}

/// How much of the ground around continent-local point `p`, whose natural ground is
/// `ground` voxels, the voxel world makes sandy beach, 0 to 1, with the scatter along the
/// beach's edge averaged out: for the far view, which must agree with the near terrain.
pub fn beach_share(c: &Continent, p: Vec2, ground: f32) -> f32 {
    let inland = coast::inland(c, p);
    if inland == f32::MAX {
        return 0.0;
    }
    let wx = c.desc.mx as f64 * MACRO_SIZE as f64 + p.x as f64;
    let wz = c.desc.mz as f64 * MACRO_SIZE as f64 + p.y as f64;
    let reach = coast::beach_reach(c.desc.seed, wx, wz);
    let reach = reach + coast::WATERLINE_REACH * (1.0 - smoothstep(m(0.8), m(1.2), ground));
    let beach = (1.0 - smoothstep(reach - m(1.2), reach + m(1.2), inland)) * (1.0 - smoothstep(m(2.2), m(2.6), ground));
    if beach <= 0.0 {
        return 0.0;
    }
    // Round a river mouth the shore is tidal flat, sand only where it is barely above
    // the water (see `flat_is_sand`), and grass above.
    let flats = smoothstep(0.35, 0.65, coast::estuary(c, p)) * smoothstep(m(0.4), m(0.8), ground);
    beach * (1.0 - flats)
}

/// Whether a river bank or tidal flat whose ground is `ground` voxels is bare wet sand
/// rather than the grass of the land around it: the flats barely above the water are,
/// up to a height that wanders with `patch` (0 to 1, smooth over several voxels), so
/// the odd tongue of grass runs down onto the sand and of sand up into the grass.
pub fn flat_is_sand(ground: f32, patch: f32) -> bool {
    ground < m(0.6) + m(0.8) * (patch - 0.5)
}

/// Width of the patches [`ground_patch`] varies the ground in, in voxels.
const PATCH: f64 = m64(7.2);

/// Noise that varies smoothly over several voxels, 0 to 1, by which the ground's
/// materials change in broad patches. `seed` is the world's.
pub fn ground_patch(seed: u32, wx: f64, wz: f64) -> f32 {
    perlin2(seed ^ 0x9a7c, wx / PATCH, wz / PATCH) * 0.5 + 0.5
}

/// Quantises a river's water level into flat pools separated by drops.
///
/// Only some integer levels are allowed, chosen by hash; water sits at the highest
/// allowed level at or below its simulated level. Because this is a non-decreasing
/// function of the level alone, the result still never rises downstream. On a gentle
/// river the allowed levels are far apart along its length, giving long still pools
/// and the odd weir; on a steep one they come quickly, giving cascades. Most levels are
/// kept, so most drops are a single subtle step of one block; missing levels become
/// taller falls, more often at altitude. Takes simulation units and returns voxels, so
/// pools keep the same height however fine the voxels are.
pub fn pool_level(seed: u32, level: f32) -> i32 {
    let mut k = level.floor() as i32;
    while k > 0 {
        let keep = match k {
            ..24 => 0.85,
            24..120 => 0.75,
            _ => 0.60,
        };
        if unit(hash2(seed ^ 0x9001, k, 11)) < keep {
            break;
        }
        k -= 1;
    }
    k.max(0) * BLOCK
}

/// Samples the surface for the voxel columns of one chunk (or any small area).
pub struct Sampler<'a> {
    c: &'a Continent,
    world_seed: u32,
    /// The square it was made for: its corner and width, in continent-local voxels.
    area: (i32, i32, i32),
    pieces: Vec<Piece>,
    /// Waterfalls whose cliff can reach the area.
    falls: Vec<Fall>,
    /// Springs whose pools can reach the area.
    springs: Vec<Spring>,
    /// Heads of the streams in the area that have no spring pool.
    heads: Vec<Vec2>,
    /// River deltas that can reach the area.
    deltas: Vec<coast::Delta>,
    /// River mouths whose estuaries can reach the area, and the shores of its grid cells.
    mouths: Vec<coast::Mouth>,
    shores: coast::Shores,
    trail_points: Vec<TrailPoint>,
    pads: Vec<Pad>,
    /// Trees planted by hand that features in the area must know of, and the ground worn
    /// round each village tree that reaches it.
    planted: Vec<crate::features::Planted>,
    rings: Vec<crate::settlements::tree::WornRing>,
    /// Small ravines that can reach the area.
    ravines: Vec<ravine::Ravine>,
}

impl<'a> Sampler<'a> {
    /// Prepares to sample columns in the square starting at continent-local voxel
    /// `(lx0, lz0)` and `span` voxels wide.
    pub fn new(c: &'a Continent, world_seed: u32, lx0: i32, lz0: i32, span: i32) -> Self {
        Self::with_network(c, world_seed, lx0, lz0, span, &c.trails)
    }

    /// [`Self::new`], reading the trails and pads of `net` in place of the continent's
    /// own: for sampling the finished ground while the network is still being built.
    pub fn with_network(c: &'a Continent, world_seed: u32, lx0: i32, lz0: i32, span: i32, net: &crate::trails::Network) -> Self {
        let cs = c.cell_size();
        let widest = Continent::river_width(c.max_discharge.max(MIN_RIVER_Q)) * OLD_VOXEL;
        // A piece lies within a cell of its node, so gather nodes that close plus the
        // farthest a river can reach, or be looked for by the cliffs and ravines beside it.
        let margin = reach(widest * 0.5) + cs * (3.0 + SINUOSITY_CELLS * 1.5) + RIVER_GUARD;
        let cell = |v: f32| ((v / cs).floor() as i32).clamp(1, c.size as i32 - 2) as usize;
        let (x0, x1) = (cell(lx0 as f32 - margin), cell((lx0 + span) as f32 + margin));
        let (z0, z1) = (cell(lz0 as f32 - margin), cell((lz0 + span) as f32 + margin));

        let mut falls = Vec::new();
        let mut springs = Vec::new();
        let mut heads = Vec::new();
        let mut pieces = Vec::new();
        for z in z0..=z1 {
            for x in x0..=x1 {
                add_pieces(c, z * c.size + x, &mut pieces);
                if let Some(f) = Fall::at(c, world_seed, z * c.size + x) {
                    falls.push(f);
                }
                if let Some(s) = Spring::at(c, world_seed, z * c.size + x) {
                    springs.push(s);
                } else if let Some(h) = Spring::head(c, z * c.size + x) {
                    heads.push(h);
                }
            }
        }
        let (lo, hi) = (
            vec2(lx0 as f32, lz0 as f32),
            vec2((lx0 + span) as f32, (lz0 + span) as f32),
        );
        // Keep the pieces whose banks reach the area, and those far enough off for the
        // cliffs and ravines in it to need to know where the water is.
        let (glo, ghi) = (lo - RIVER_GUARD, hi + RIVER_GUARD);
        pieces.retain(|p| p.lo.x <= ghi.x && p.hi.x >= glo.x && p.lo.y <= ghi.y && p.hi.y >= glo.y);
        falls.retain(|f| {
            let r = Vec2::splat(f.radius);
            let (a, b) = (f.pos - r, f.pos + r);
            a.x <= hi.x && b.x >= lo.x && a.y <= hi.y && b.y >= lo.y
        });
        springs.retain(|s| {
            let r = Vec2::splat(s.reach());
            let (a, b) = (s.pos - r, s.pos + r);
            a.x <= hi.x && b.x >= lo.x && a.y <= hi.y && b.y >= lo.y
        });
        heads.retain(|h| h.x >= lo.x && h.x <= hi.x && h.y >= lo.y && h.y <= hi.y);
        let (trail_points, pads) = net.gather(lo, hi);
        let wide = crate::features::PLANTED_REACH as f32 + 1.0;
        let planted = net.planted.iter().filter(|t| (t.x as f32) >= lo.x - wide && (t.x as f32) <= hi.x + wide && (t.z as f32) >= lo.y - wide && (t.z as f32) <= hi.y + wide).copied().collect();
        let rings = net
            .rings
            .iter()
            .filter(|r| {
                let q = r.reach();
                r.x + q >= lo.x && r.x - q <= hi.x && r.z + q >= lo.y && r.z - q <= hi.y
            })
            .copied()
            .collect();
        let mut s = Self {
            c,
            world_seed,
            area: (lx0, lz0, span),
            pieces,
            falls,
            springs,
            heads,
            deltas: coast::deltas(c, world_seed, lo, hi),
            mouths: coast::mouths(c, lo, hi),
            shores: coast::Shores::new(c, lo, hi),
            trail_points,
            pads,
            planted,
            rings,
            ravines: Vec::new(),
        };
        s.ravines = s.small_ravines(lo, hi);
        s
    }

    /// The small ravines that open within reach of the area from `lo` to `hi`.
    fn small_ravines(&self, lo: Vec2, hi: Vec2) -> Vec<ravine::Ravine> {
        let c = self.c;
        let origin = (c.desc.mx as i64 * MACRO_SIZE as i64, c.desc.mz as i64 * MACRO_SIZE as i64);
        let cell = |v: f32, o: i64| ((v as i64 + o).div_euclid(ravine::CELL as i64)) as i32;
        let r = ravine::REACH;
        let mut out = Vec::new();
        for gz in cell(lo.y - r, origin.1)..=cell(hi.y + r, origin.1) {
            for gx in cell(lo.x - r, origin.0)..=cell(hi.x + r, origin.0) {
                let Some(rv) = ravine::Ravine::in_cell(self.world_seed, gx, gz, origin) else { continue };
                let p = rv.centre;
                // Wholly inside this continent, and only where it can reach the area.
                let span = MACRO_SIZE as f32;
                if p.x < r || p.y < r || p.x > span - r || p.y > span - r {
                    continue;
                }
                if p.x + r < lo.x || p.x - r > hi.x || p.y + r < lo.y || p.y - r > hi.y {
                    continue;
                }
                let cs = c.cell_size();
                let max = (c.size - 1) as f32;
                let (fx, fz) = ((p.x / cs - 0.5).clamp(0.0, max), (p.y / cs - 0.5).clamp(0.0, max));
                let i = (fz.round() as usize).min(c.size - 1) * c.size + (fx.round() as usize).min(c.size - 1);
                if c.ocean[i] || c.lake[i] != NO_LAKE {
                    continue;
                }
                let (wx, wz) = (origin.0 as f64 + p.x as f64, origin.1 as f64 + p.y as f64);
                let (ground, slope) = natural_ground(c, self.world_seed, fx, fz, wx, wz);
                if !ravine::suits(ground, slope * OLD_VOXEL / cs, cliff::hardness(self.world_seed, wx, wz)) {
                    continue;
                }
                // Well away from any river: the pieces gathered reach this far past
                // the area, which is enough to see every river within 30 m of a centre
                // that can touch it.
                if self.river_beside(p).is_some_and(|(sd, _)| sd < m(30.0)) {
                    continue;
                }
                out.push(rv);
            }
        }
        out
    }

    /// Whether the square it was made for holds every column within `reach` of
    /// continent-local `(lx, lz)`.
    pub fn covers(&self, lx: i32, lz: i32, reach: i32) -> bool {
        let (x0, z0, span) = self.area;
        lx - reach >= x0 && lz - reach >= z0 && lx + reach < x0 + span && lz + reach < z0 + span
    }

    /// The continent it samples.
    pub fn continent(&self) -> &'a Continent {
        self.c
    }

    /// How far in from its wall continent-local column `(lx, lz)` is, if it lies in a
    /// small ravine.
    pub fn ravine_at(&self, lx: i32, lz: i32) -> Option<f32> {
        let p = vec2(lx as f32 + 0.5, lz as f32 + 0.5);
        let c = self.c;
        let wx = (c.desc.mx as i64 * MACRO_SIZE as i64 + lx as i64) as f64;
        let wz = (c.desc.mz as i64 * MACRO_SIZE as i64 + lz as i64) as f64;
        self.ravines.iter().filter(|r| r.near(p)).filter_map(|r| r.at(p, wx, wz)).map(|s| s.inside).filter(|&i| i > 0.0).reduce(f32::max)
    }

    /// The small ravines that can reach the area.
    pub fn ravines(&self) -> &[ravine::Ravine] {
        &self.ravines
    }

    /// The trees planted by hand that features placed in the area must know of.
    pub fn planted(&self) -> &[crate::features::Planted] {
        &self.planted
    }

    /// Springs whose pools can reach the area.
    pub fn springs(&self) -> &[Spring] {
        &self.springs
    }

    /// Heads of streams in the area with no spring pool, each the middle of a voxel
    /// column in continent-local voxels.
    pub fn heads(&self) -> &[Vec2] {
        &self.heads
    }

    /// The column at continent-local voxel `(lx, lz)`.
    pub fn column(&self, lx: i32, lz: i32) -> Column {
        let mut column = self.unstepped(lx, lz);
        // An old place's steep fields, stepped into terraces once the trails and
        // buildings are down, well clear of both (see `farmland::terrace`).
        if let Some(stepped) = crate::settlements::farmland::terrace::step(self.c, self.world_seed, lx, lz, &column) {
            column.ground = stepped;
        }
        // Paddies levelled and flooded, and the ditches of drained land (see
        // `farmland::water`).
        crate::settlements::farmland::water::shape(self.c, self.world_seed, lx, lz, &mut column);
        column
    }

    /// [`Self::column`] as it lies before any field is stepped into terraces.
    pub(crate) fn unstepped(&self, lx: i32, lz: i32) -> Column {
        let c = self.c;
        let cs = c.cell_size();
        let p = vec2(lx as f32 + 0.5, lz as f32 + 0.5);
        // Position in the grid of cell centres.
        let max = (c.size - 1) as f32;
        let (fx, fz) = ((p.x / cs - 0.5).clamp(0.0, max), (p.y / cs - 0.5).clamp(0.0, max));
        let (x0, z0) = ((fx as usize).min(c.size - 2), (fz as usize).min(c.size - 2));
        let corners = [
            z0 * c.size + x0,
            z0 * c.size + x0 + 1,
            (z0 + 1) * c.size + x0,
            (z0 + 1) * c.size + x0 + 1,
        ];
        let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
        let bilinear = |f: &[f32]| {
            let a = f[corners[0]] + (f[corners[1]] - f[corners[0]]) * tx;
            let b = f[corners[2]] + (f[corners[3]] - f[corners[2]]) * tx;
            a + (b - a) * tz
        };
        let lake = corners.iter().map(|&i| c.lake[i]).fold(NO_LAKE, f32::max);
        let near_sea = corners.iter().any(|&i| c.ocean[i]);

        // World coordinates, so detail and borders line up across continents.
        let wx = (c.desc.mx as i64 * MACRO_SIZE as i64 + lx as i64) as f64;
        let wz = (c.desc.mz as i64 * MACRO_SIZE as i64 + lz as i64) as f64;
        let seed = self.world_seed;

        let (mut ground, slope) = natural_ground(c, seed, fx, fz, wx, wz);
        let mut water: Option<i32> = None;
        let mut cover = Cover::Land;
        // The nearest river within RIVER_GUARD, looked up only by the rare columns a
        // cliff or ravine touches.
        let beside_cell = std::cell::OnceCell::new();
        let beside = || *beside_cell.get_or_init(|| self.river_beside(p));
        if lake == NO_LAKE && !near_sea {
            let slope = slope * OLD_VOXEL / cs;
            let natural = ground;
            // A large fault step stands as a sheer face over its talus, in place of the
            // grid's ramp. Beside a river it eases back to the ramp the river was routed
            // over, so the step neither dams the channel nor drops the bank into it.
            let scarp = c.scarp(lx, lz).and_then(|s| {
                let guard = beside().map_or(1.0, |(sd, _)| smoothstep(CLIFF_GUARD * 0.5, CLIFF_GUARD, sd));
                (guard > 0.0).then_some((s, guard))
            });
            // A cliff's face stands on the valley side, its foot clear above the river.
            let mut part = match scarp {
                Some((s, guard)) => {
                    ground += s.lift * guard;
                    if s.face && guard > 0.5 {
                        cliff::Part::Face(1.0)
                    } else if unit(hash2(seed ^ 0x5ca3, lx >> 1, lz >> 1)) < s.scree * guard {
                        cliff::Part::Foot(1.0)
                    } else {
                        cliff::Part::None
                    }
                }
                None => cliff::apply(seed, slope, wx, wz, &mut ground, |base| match beside() {
                    Some((sd, level)) => {
                        let far = smoothstep(CLIFF_GUARD * 0.5, CLIFF_GUARD, sd);
                        far.max(smoothstep(level + m(2.0), level + m(6.0), base))
                    }
                    None => 1.0,
                }),
            };
            for f in &self.falls {
                let d = (p - f.pos).length();
                if d < f.radius {
                    // The face is cut down into the ground below the lip; the ground
                    // above it is never heaped up into a platform round the lip.
                    let before = ground;
                    let fall = f.cut(d, beside().map_or(f32::MAX, |b| b.0), slope, wx, wz, &mut ground);
                    ground = ground.min(before);
                    if part == cliff::Part::None {
                        part = fall;
                    }
                }
            }
            // Whatever the cliffs and falls did, the ground beside a river is not cut
            // below its water: the valley floor stays a floor. Further out the limit
            // falls away at 45 degrees, so it never makes a step of its own.
            if ground < natural
                && let Some((sd, level)) = beside()
            {
                let floor = level + m(1.0) - (sd - CLIFF_GUARD * 0.5).max(0.0);
                if ground < floor {
                    ground = floor.min(natural);
                    if !matches!(part, cliff::Part::Face(_)) {
                        part = cliff::Part::None;
                    }
                }
            }
            match part {
                cliff::Part::Face(_) => cover = Cover::Cliff,
                cliff::Part::Foot(p) if unit(hash2(seed ^ 0x5c4e, lx >> 1, lz >> 1)) < p => cover = Cover::Scree,
                _ => {}
            }
        }
        // Coasts: sea cliffs, shingle, boulders, dunes and estuary flats.
        // How far in from the grid's coastline the column lies, and the shore there. Both
        // are measured from the shore alone, never from which square of the grid the
        // column is in, so nothing about the coast shows the grid's squares.
        let inland_cell = std::cell::OnceCell::new();
        let inland = || *inland_cell.get_or_init(|| coast::inland(c, p));
        let lookup_cell = std::cell::OnceCell::new();
        let lookup = || *lookup_cell.get_or_init(|| blend::lookup(c, seed, lx, lz));
        let shore_at = || {
            let fade = coast::shore_fade(c, seed, inland(), wx, wz);
            self.shores.at(c, &corners, tx, tz, p, &self.mouths, lookup().land_biome(c), fade)
        };
        let mut shore = (near_sea && lake == NO_LAKE).then(shore_at);
        if let Some(s) = &mut shore
            && let Some(rock) = s.shape(seed, slope * OLD_VOXEL / cs, wx, wz, &mut ground)
        {
            cover = rock;
        }
        let mut river = f32::MAX;

        // Standing water this column could be under: it must not be given river banks.
        let lake_level = (lake != NO_LAKE).then(|| pool_level(c.desc.seed, lake));
        let submerged = (near_sea && ground < 0.0)
            || lake_level.is_some_and(|k| ground < k as f32 - 1.0);

        // The river whose channel edge is nearest.
        // (signed distance to the channel edge, half-width, water level there, water
        // level a couple of voxels upstream, and the same as though no waterfall were
        // there, extra depth of a plunge pool,
        // how far a mouth has shoaled towards the sea floor, nearest point on the
        // centreline)
        let mut nearest: Option<(f32, f32, f32, f32, f32, f32, f32)> = None;
        for piece in &self.pieces {
            if !piece.near(p, 0.0) {
                continue;
            }
            let (dist, t, _) = piece.nearest(p);
            let hw = piece.half_width(t);
            let sd = dist - hw;
            if nearest.is_none_or(|n| sd < n.0) {
                // Under a waterfall the bed is scoured into a pool.
                let plunge = piece.plunge() * OLD_VOXEL;
                let pool = if plunge > 0.0 {
                    (plunge * 0.3).min(m(3.0)) * (1.0 - smoothstep(0.0, m(3.0) + hw * 2.0, t * piece.length))
                } else {
                    0.0
                };
                // Out at sea a river mouth shoals to the sea floor rather than ending in a
                // deep rounded hole.
                let seaward = if piece.nodes[1] == piece.nodes[2] { smoothstep(0.2, 0.95, t) } else { 0.0 };
                nearest = Some((sd, hw, piece.level(t), piece.level_above(t, m(0.8)), piece.even_level_above(t, m(0.8)), pool, seaward));
            }
        }
        if let Some((sd, hw, level, upstream_level, even_level, pool, seaward)) = nearest {
            river = sd;
            let mut k = pool_level(c.desc.seed, level);
            // Where the channel runs on out into a lake, its water is the lake's: a river
            // entering a lake comes down to the lake's level at the shore instead of
            // running on across it as a raised ribbon.
            if let Some(lk) = lake_level
                && ground < lk as f32 - 1.0
            {
                k = k.min(lk);
            }
            // Beside a tidal reach the water is the sea's, and ground below it is under
            // the sea wherever it lies. Were that left to whether the column's square of
            // the grid touches the sea, the banks built over such ground would stop dead
            // along the sides of the square.
            let submerged = submerged || (k == 0 && ground < 0.0 && lake == NO_LAKE);
            if sd < 0.0 {
                // In the channel: a parabolic bed, deepest mid-stream.
                let depth = (m(0.48) + 0.44 * hw).clamp(m(0.8), m(5.6)) + pool;
                let across = 1.0 + sd / hw; // 0 at the centre, 1 at the edge
                let mut bed = k as f32 - 1.01 - depth * (1.0 - across * across);
                bed += (ground.min(k as f32 - 1.6) - bed).max(0.0) * seaward;
                cover = Cover::RiverBed;
                if k == 0 {
                    // A tidal reach: a sandy bed, with bars in the wider channels.
                    cover = Cover::SeaFloor;
                    if hw > m(2.5) && !submerged {
                        bed = coast::sand_bar(seed, wx, wz, across, bed);
                        if bed >= -1.0 {
                            cover = Cover::Beach;
                        }
                    }
                }
                ground = if submerged { ground.min(bed) } else { bed };
                water = Some(k);
            } else if !submerged {
                // Banks meet the water flush with its surface, then rise (or fall) to
                // the surrounding terrain, laid back the further they have to climb so
                // the valley side slopes rather than standing as a wall. Where the land
                // is lower than the river this builds the levee that keeps the water in.
                // Beside a drop the bank holds the level of the pool above it for a
                // couple of voxels, so the upper pool cannot spill around the lip.
                //
                // Only the water's edge follows the pools. The water steps down from
                // pool to pool, and a bank that stepped with it all the way out would
                // cut every drop across the whole valley floor as a terrace. A few
                // metres from the water the bank instead rises from the river's smooth
                // simulated level, which is never below the pool's, so the valley floor
                // (and a levee, where the stream runs along a hillside) slopes evenly
                // down the valley.
                //
                // At a waterfall the simulated level itself steps: the pool above holds
                // its level right to the lip. Beyond the few metres that hold the pool
                // in, the land follows the level the river would have had without the
                // fall. Followed out to the bank's full reach, the step stood as a
                // straight wall of earth running out across the valley floor from either
                // side of the lip, square to the stream (#170).
                let lip = pool_level(c.desc.seed, upstream_level) as f32 - 0.5;
                let smooth = (upstream_level * OLD_VOXEL - 0.5).max(lip);
                let even = even_level * OLD_VOXEL - 0.5;
                let bank = lip + (smooth - lip) * smoothstep(m(0.4), m(3.2), sd);
                let bank = bank + (even - smooth) * smoothstep(m(3.2), m(6.4), sd);
                let width = bank_reach(hw, ground - even);
                if sd < width {
                    ground = bank + (ground - bank) * smoothstep(0.0, width, sd);
                    if sd < m(1.28) && seaward < 0.3 {
                        cover = Cover::Bank;
                    }
                }
            }
        }

        // Springs: a small round pool where a stream begins, ringed with wet stone.
        if lake == NO_LAKE && !near_sea {
            for s in &self.springs {
                let d = (p - s.pos).length();
                // Beside the stream already flowing out, the rim must not dam it.
                if d < s.reach() && !(d >= s.radius && water.is_some()) {
                    let (w, edge) = s.shape(d, wx, wz, &mut ground);
                    river = river.min(edge);
                    if let Some(w) = w {
                        water = Some(water.map_or(w, |v| v.max(w)));
                        cover = Cover::RiverBed;
                    } else if Spring::wet(edge) && !matches!(cover, Cover::RiverBed | Cover::Cliff) {
                        cover = Cover::Spring;
                    }
                }
            }
        }

        // Deltas build out into the sea in front of big slow rivers.
        if near_sea && cover != Cover::RiverBed && cover != Cover::SeaFloor {
            for d in &self.deltas {
                if let Some(flat) = d.shape(p, wx, wz, &mut ground) {
                    cover = flat;
                }
            }
        }

        // Small ravines, kept clear of water, trails and landmarks. `river` is only known
        // within a few metres of a channel, so the distance comes from the wider search.
        if lake == NO_LAKE && !near_sea && matches!(cover, Cover::Land | Cover::Cliff | Cover::Scree) {
            for r in &self.ravines {
                if !r.near(p) {
                    continue;
                }
                let Some(spot) = r.at(p, wx, wz) else { continue };
                let fade = beside().map_or(1.0, |(sd, _)| smoothstep(m(10.0), m(25.0), sd)) * self.trail_fade(p);
                let depth = (spot.depth * fade).min(ground - m(6.0));
                if depth < m(1.2) {
                    continue;
                }
                if spot.inside > 0.0 {
                    // A floor of rubble, with patches of soil where moss and ferns take hold.
                    ground -= depth;
                    let soil = perlin2(seed ^ 0x5a42, wx / m64(5.0), wz / m64(5.0)) + (unit(hash2(seed ^ 0x5a43, lx, lz)) - 0.5) * 0.5;
                    cover = if soil > 0.05 { Cover::Land } else { Cover::Scree };
                    break;
                } else if spot.inside > -1.5 && depth > m(1.6) {
                    // The top of a wall.
                    cover = Cover::Cliff;
                }
            }
        }

        if let Some(k) = lake_level
            && ground < k as f32 - 1.0
        {
            water = Some(water.map_or(k, |w| w.max(k)));
            if cover != Cover::RiverBed {
                cover = Cover::LakeBed;
            }
        }
        if ground < -1.0 {
            water = Some(water.map_or(0, |w| w.max(0)));
            if cover == Cover::Land {
                cover = Cover::SeaFloor;
            }
        } else if cover == Cover::Land && (near_sea || (lake == NO_LAKE && ground < m(4.0))) {
            // The beach reaches a varying way in from the shore, its edge fraying into the
            // land over a few voxels, and a little further where the ground is barely above
            // the water, which can lie inland of the grid's coastline. It is measured from
            // the shore alone and runs on past the columns treated as coastal, so the
            // squares of the grid never show along its edge.
            //
            // The scatter moves the edge a voxel or so either way and no more: the
            // heights the beach stops at are scattered only as far as the slope carries
            // them that distance, or on flat ground sand and grass would mix in a broad
            // band of speckle rather than along a frayed line.
            let cseed = c.desc.seed;
            let scatter = coast::beach_scatter(cseed, wx, wz);
            let ground = ground + scatter * (slope * OLD_VOXEL / cs * 2.5).min(m(0.12));
            let reach = coast::beach_reach(cseed, wx, wz) + coast::WATERLINE_REACH * (1.0 - smoothstep(m(0.8), m(1.2), ground));
            let strand = inland() + scatter * m(1.0) < reach;
            match &shore {
                Some(s) => cover = s.cover(ground, strand).unwrap_or(cover),
                None if !near_sea && strand => {
                    let mut s = shore_at();
                    s.pick_strand(seed, slope * OLD_VOXEL / cs, wx, wz);
                    cover = s.cover(ground, true).unwrap_or(cover);
                }
                None if strand && ground < m(2.4) => cover = Cover::Beach,
                None => {}
            }
        }

        let (clear, worn) = self.apply_trails(p, lx, lz, slope * OLD_VOXEL / cs, &mut ground, &mut cover, river, water, lake_level, near_sea);

        // Dry ground on the sea's side of the grid's coastline (flats, bars, the foot of
        // a beach) belongs to the land beside it. Left as the sea's it would be bare
        // sand to the last voxel of the grid's square, whatever the shore was doing.
        let mut biome = lookup().biome(c);
        if biome == Biome::Ocean && water.is_none() {
            biome = lookup().land_biome(c);
        }

        Column {
            ground,
            water,
            cover,
            biome,
            temperature: bilinear(&c.temperature),
            river,
            clear,
            worn,
        }
    }

    /// 1 well away from trails and landmarks, falling to 0 within a few metres of them.
    fn trail_fade(&self, p: Vec2) -> f32 {
        let mut d2 = f32::MAX;
        for t in &self.trail_points {
            d2 = d2.min((t.x - p.x).powi(2) + (t.z - p.y).powi(2));
        }
        let mut d = d2.sqrt() - TRAIL_CLEARANCE;
        for pad in &self.pads {
            d = d.min((p - vec2(pad.x, pad.z)).length() - pad.radius);
        }
        smoothstep(m(3.0), m(8.0), d)
    }

    /// The landmark whose clearing reaches continent-local column `(lx, lz)`, if any: how
    /// far the column is from the edge of its pad, and how neglected the place is.
    pub fn site_clearing(&self, lx: i32, lz: i32) -> Option<(f32, f32)> {
        let p = vec2(lx as f32 + 0.5, lz as f32 + 0.5);
        self.pads
            .iter()
            .filter(|pad| pad.walled)
            .map(|pad| ((p - vec2(pad.x, pad.z)).length() - pad.radius, pad.neglect))
            .filter(|&(d, _)| d < crate::trails::CLEARING)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// The river channel whose edge is nearest `p`, if one is within `RIVER_GUARD`:
    /// the distance to its edge, and its smooth water level there in voxels.
    fn river_beside(&self, p: Vec2) -> Option<(f32, f32)> {
        let mut best: Option<(f32, f32)> = None;
        for piece in &self.pieces {
            if !piece.near(p, RIVER_GUARD) {
                continue;
            }
            let (dist, t, _) = piece.nearest(p);
            let sd = dist - piece.half_width(t);
            if sd < RIVER_GUARD && best.is_none_or(|b| sd < b.0) {
                best = Some((sd, piece.level(t) * OLD_VOXEL));
            }
        }
        best
    }

    /// Where a lake's grid reaches continent-local column `(lx, lz)`: how far its
    /// natural ground lies below the lake's water, in voxels (more than 1 out in the
    /// lake, as [`column`](Self::column) decides it, and less up on the shore).
    /// `None` away from lakes.
    fn lake_depth(&self, lx: i32, lz: i32) -> Option<f32> {
        let c = self.c;
        let cs = c.cell_size();
        let max = (c.size - 1) as f32;
        let (fx, fz) = (((lx as f32 + 0.5) / cs - 0.5).clamp(0.0, max), ((lz as f32 + 0.5) / cs - 0.5).clamp(0.0, max));
        let (x0, z0) = ((fx as usize).min(c.size - 2), (fz as usize).min(c.size - 2));
        let corners = [z0 * c.size + x0, z0 * c.size + x0 + 1, (z0 + 1) * c.size + x0, (z0 + 1) * c.size + x0 + 1];
        let lake = corners.iter().map(|&i| c.lake[i]).fold(NO_LAKE, f32::max);
        if lake == NO_LAKE {
            return None;
        }
        let wx = (c.desc.mx as i64 * MACRO_SIZE as i64 + lx as i64) as f64;
        let wz = (c.desc.mz as i64 * MACRO_SIZE as i64 + lz as i64) as f64;
        let (ground, _) = natural_ground(c, self.world_seed, fx, fz, wx, wz);
        Some(pool_level(c.desc.seed, lake) as f32 - ground)
    }

    /// Levels the ground under landmarks and along trails. Returns the distance to the
    /// nearest such thing, and on a trail column what the trail was worn into. `slope`
    /// is the steepness of the smooth land, in voxels of rise per voxel.
    ///
    /// Water is never disturbed: only dry columns change, the ground right beside a
    /// channel is left exactly as the river made it, and nothing can sink below a
    /// neighbouring water surface. That keeps water contained by construction.
    #[allow(clippy::too_many_arguments)]
    fn apply_trails(
        &self,
        p: Vec2,
        lx: i32,
        lz: i32,
        slope: f32,
        ground: &mut f32,
        cover: &mut Cover,
        river: f32,
        water: Option<i32>,
        lake_level: Option<i32>,
        near_sea: bool,
    ) -> (f32, Option<Worn>) {
        if self.trail_points.is_empty() && self.pads.is_empty() && self.rings.is_empty() {
            return (f32::MAX, None);
        }
        let mut worn = None;
        let top = ground.floor() as i32;
        let dry = water.is_none_or(|k| top >= k - 1);
        let guard = if river == f32::MAX { 1.0 } else { smoothstep(m(1.6), m(4.8), river) };
        let mut clear = f32::MAX;

        // Trail points lie 0.8 m apart, so the nearest point is close enough to the
        // nearest point on the curve.
        let mut any = f32::MAX;
        let mut paved: Option<(f32, &TrailPoint)> = None;
        // The next nearest, which with the nearest gives the way the trail runs.
        let mut second: Option<(f32, &TrailPoint)> = None;
        for t in &self.trail_points {
            let d2 = (t.x - p.x).powi(2) + (t.z - p.y).powi(2);
            any = any.min(d2);
            if t.half_width > 0.0 {
                if paved.is_none_or(|b| d2 < b.0) {
                    second = paved;
                    paved = Some((d2, t));
                } else if second.is_none_or(|b| d2 < b.0) {
                    second = Some((d2, t));
                }
            }
        }
        if any != f32::MAX {
            clear = clear.min(any.sqrt() - TRAIL_CLEARANCE);
        }

        if let Some((d2, t)) = paved
            && dry
        {
            let d = d2.sqrt();
            let w = shoulder_weight(t, *ground, d) * guard;
            if w > 0.0 {
                *ground += (t.y - *ground) * w;
                let ragged = crate::trails::tread::edge(self.world_seed, p, lx, lz, t.half_width);
                if d < t.half_width + ragged && guard > 0.5 && matches!(*cover, Cover::Land | Cover::Beach | Cover::Bank | Cover::Scree | Cover::Cliff) {
                    let dir = second.map_or(Vec2::X, |(_, u)| vec2(u.x - t.x, u.z - t.z).normalize_or(Vec2::X));
                    worn = Some(Worn {
                        under: *cover,
                        slope,
                        half_width: t.half_width,
                        offset: d,
                        dir,
                        point: hash2(self.world_seed ^ 0x7a12, (t.x * 4.0) as i32, (t.z * 4.0) as i32),
                        grain: crate::trails::tread::grain(self.world_seed, p),
                    });
                    *cover = Cover::Trail;
                }
            }
        }

        // Landmarks last, so a trail passing through one cannot tilt its level ground.
        for pad in &self.pads {
            let d = (p - vec2(pad.x, pad.z)).length() - pad.radius;
            clear = clear.min(d);
            if !dry || d >= m(4.8) {
                continue;
            }
            // Where the ground beside a pad stands well above or below it, the pad is a
            // terrace: cut into the slope or built out from it with a sharp edge, the
            // step held by a wall stamped with the site. Not where a trail comes in: that
            // ramps up to the pad as before.
            let by_trail = paved.is_some_and(|(d2, t)| d2.sqrt() < t.half_width + TERRACE_TRAIL_GAP);
            if pad.walled && guard >= 1.0 && (*ground - pad.y).abs() > TERRACE_STEP && !by_trail {
                if d < 0.0 {
                    *ground = pad.y;
                } else if d < TERRACE_RING {
                    *ground = ground.min(pad.y);
                }
            } else {
                let w = (1.0 - smoothstep(0.0, m(4.8), d)) * guard;
                *ground += (pad.y - *ground) * w;
            }
            // Bare where people walk about the place.
            // A town's square (#203) is paved on the sand of a shore as anywhere.
            let sand = pad.paved && matches!(*cover, Cover::Beach | Cover::Shingle | Cover::Dune);
            if d < 0.0 && guard > 0.5 && (matches!(*cover, Cover::Land | Cover::Bank | Cover::Scree) || sand) && pad.worn(self.world_seed, p, lx, lz) {
                // Worn as a well-used footpath is, into whatever ground the place stands on:
                // midway across it, so neither grassed down the middle nor ragged at the edge.
                let half_width = m(0.6);
                worn = Some(Worn {
                    under: *cover,
                    slope,
                    half_width,
                    offset: half_width * 0.5,
                    dir: Vec2::X,
                    point: hash2(self.world_seed ^ 0x7a12, lx, lz),
                    grain: crate::trails::tread::grain(self.world_seed, p),
                });
                *cover = Cover::Trail;
            }
            // A town's square (#203) is paved over, the ways across it too, the paving
            // stamped with the town: worn as faintly as a trace, so no duckboards or log
            // steps are laid on it.
            if pad.paved
                && d < 0.0
                && *cover == Cover::Trail
                && let Some(w) = worn.as_mut()
            {
                w.half_width = w.half_width.min(m(0.3));
            }
        }
        // The ground trodden bare round a village tree. It clears nothing: the tree stands.
        for ring in &self.rings {
            if dry && let Some(w) = ring.wear(self.world_seed, p, lx, lz, *cover, slope) {
                worn = Some(w);
                *cover = Cover::Trail;
            }
        }

        if dry {
            // Whatever was done above, dry ground stays dry and keeps holding its water in.
            if let Some(k) = lake_level
                && top >= k - 1
            {
                *ground = ground.max(k as f32 - 0.5);
            }
            if near_sea && top >= 0 {
                *ground = ground.max(0.5);
            }
        }
        (clear, worn)
    }
}

/// How far ground `d` from the centreline is drawn to the height of the trail point `t`
/// (from 1 on the worn strip to 0 beyond its shoulder), where the ground stands at
/// `ground`. The shoulder is wider where the trail is cut deeper into the land.
pub fn shoulder_weight(t: &TrailPoint, ground: f32, d: f32) -> f32 {
    let rise = (t.y - ground).abs();
    let shoulder = (rise * 1.3).clamp(m(1.6), m(6.4));
    if d >= t.half_width + shoulder {
        return 0.0;
    }
    1.0 - smoothstep(t.half_width, t.half_width + shoulder, d)
}

/// Adds the river pieces that pass node `i`.
pub fn add_pieces(c: &Continent, i: usize, out: &mut Vec<Piece>) {
    let is_river = |j: usize| !c.ocean[j] && c.discharge[j] >= MIN_RIVER_Q;
    if !is_river(i) {
        return;
    }
    // A node on the outermost ring of the grid is land only where a range crosses into
    // the next continent, and is where its water leaves this one: no channel runs on
    // from it, and it has no neighbours beyond the grid to look for feeders among.
    let (x, z) = (i % c.size, i / c.size);
    if x == 0 || z == 0 || x == c.size - 1 || z == c.size - 1 {
        return;
    }
    let r = c.rcv[i] as usize;
    let (pi, pr) = (node(c, i), node(c, r));
    let exit = (pi + pr) * 0.5;
    let width = |j: usize| Continent::river_width(c.discharge[j]) * OLD_VOXEL * funnel(c, j, c.discharge[j]);
    let (wi, li) = (width(i), river_level(c, i));
    // Sea level is 0; the last piece of a river runs down to it.
    let lr = river_level(c, r);
    // Above a waterfall the pool holds its level right to the lip.
    let even_exit = (li + lr) * 0.5;
    let exit_level = if fall_drop(c, i) > 0.0 { li } else { even_exit };

    let size = c.size as isize;
    let mut fed = false;
    for dz in -1..=1isize {
        for dx in -1..=1isize {
            let d = (i as isize + dz * size + dx) as usize;
            if d != i && c.rcv[d] as usize == i && is_river(d) {
                fed = true;
                let pd = node(c, d);
                // Below a waterfall the pool starts at the foot of the fall.
                let ld = river_level(c, d);
                let (start, lip) = if fall_drop(c, d) > 0.0 { (li, ld) } else { ((ld + li) * 0.5, (ld + li) * 0.5) };
                let mut piece = Piece::new((pd + pi) * 0.5, pi, exit, (width(d), wi), (start, li, exit_level), lip, [d, i, r]);
                piece.even2 = even_exit;
                out.push(piece);
            }
        }
    }
    if !fed {
        // A source: the stream starts at the node and widens from nothing.
        let mut piece = Piece::new(
            pi,
            (pi + exit) * 0.5,
            exit,
            (0.0, wi),
            (li, (li + exit_level) * 0.5, exit_level),
            li,
            [i, i, r],
        );
        piece.even2 = even_exit;
        out.push(piece);
    }
    if c.ocean[r] {
        // A mouth: carry the channel on into the sea, opening out as it goes.
        let open = Continent::river_width(c.discharge[i]) * OLD_VOXEL * funnel(c, r, c.discharge[i]);
        let end = mouth_end(c, i);
        out.push(Piece::new(
            exit,
            (exit + end) * 0.5,
            end,
            (wi, open * 1.3),
            (exit_level, exit_level * 0.5, 0.0),
            exit_level,
            [i, r, r],
        ));
    }
}

/// Where the channel of the river leaving node `i` for the sea ends: it runs straight on
/// from the coast until the sea is deep enough that no flat or bar in front of the coast
/// can close it off, or until it runs into the channel of a bigger river's mouth, which
/// it joins rather than crossing.
pub(crate) fn mouth_end(c: &Continent, i: usize) -> Vec2 {
    let (exit, end) = mouth_run(c, i);
    let run = end - exit;
    let n = c.size as i32;
    let (x, z) = ((i % c.size) as i32, (i / c.size) as i32);
    // Two mouths' channels can only meet if their nodes are this close: each node sits
    // within a few cells of its own cell and each channel is a few cells long.
    let span = 2 * MOUTH_CELLS as i32 + 6;
    let mut cut = 1.0f32;
    for nz in (z - span).max(1)..=(z + span).min(n - 2) {
        for nx in (x - span).max(1)..=(x + span).min(n - 2) {
            let j = (nz * n + nx) as usize;
            if j == i || c.ocean[j] || !c.ocean[c.rcv[j] as usize] || (c.discharge[j], i) <= (c.discharge[i], j) {
                continue;
            }
            let (from, to) = mouth_run(c, j);
            let other = to - from;
            let denom = run.perp_dot(other);
            if denom.abs() < 1e-3 {
                continue;
            }
            let (s, t) = ((from - exit).perp_dot(other) / denom, (from - exit).perp_dot(run) / denom);
            if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
                cut = cut.min(s);
            }
        }
    }
    // Never so short that the channel has no length at all.
    exit + run * cut.max((m(1.0) / run.length().max(1.0)).min(1.0))
}

/// Where the river leaving node `i` for the sea crosses the coast, and where its channel
/// would end out at sea with no other river in its way.
fn mouth_run(c: &Continent, i: usize) -> (Vec2, Vec2) {
    let pr = node(c, c.rcv[i] as usize);
    let exit = (node(c, i) + pr) * 0.5;
    let cs = c.cell_size();
    let ahead = (pr - exit).normalize_or_zero() * cs;
    let mut end = pr;
    for _ in 0..MOUTH_CELLS {
        if grid_height(c, end / cs) < -MOUTH_DEPTH {
            break;
        }
        end += ahead;
    }
    (exit, end)
}

/// Height of the simulated ground at continent-local voxel position `p`, in voxels,
/// without the fine relief laid over it; or `None` away from the sea, where a column
/// is not shaped as coast.
pub(crate) fn coast_ground(c: &Continent, p: Vec2) -> Option<f32> {
    let max = (c.size - 1) as f32;
    let q = (p / c.cell_size() - 0.5).clamp(Vec2::ZERO, Vec2::splat(max));
    // The grid corners the column blends between, as `Sampler::column` picks them.
    let (x0, z0) = ((q.x as usize).min(c.size - 2), (q.y as usize).min(c.size - 2));
    let near_sea = [0, 1, c.size, c.size + 1].into_iter().any(|o| c.ocean[z0 * c.size + x0 + o]);
    near_sea.then(|| bicubic_slope(c, q.x, q.y).0 * OLD_VOXEL)
}

/// Furthest a river mouth's channel runs on past the first sea cell, in cells, and the
/// depth of sea it runs out to, in simulation units.
const MOUTH_CELLS: usize = 3;
const MOUTH_DEPTH: f32 = 2.5;

/// Simulated level at which the sea's rise and fall reaches up a river: below it the
/// river is tidal, and its water stands at sea level.
const TIDAL: f32 = 2.0;

/// The water level a river keeps at node `j`, in simulation units. Near the coast the
/// simulated level eases down to sea level, so a river meets the sea flush rather than
/// over a lip. The mapping only ever lowers levels and never reverses their order, so
/// rivers still never flow uphill.
pub(crate) fn river_level(c: &Continent, j: usize) -> f32 {
    if c.ocean[j] {
        return 0.0;
    }
    let l = c.water_level[j];
    if l < TIDAL {
        0.0
    } else if l < 2.0 * TIDAL {
        (l - TIDAL) * 2.0
    } else {
        l
    }
}

/// How much wider than usual a river carrying `discharge` is at node `j`: rivers open
/// into a funnel-shaped estuary as the land flattens out over the last few metres of
/// their fall, the bigger rivers the more.
fn funnel(c: &Continent, j: usize, discharge: f32) -> f32 {
    let low = 1.0 - smoothstep(0.0, 10.0, river_level(c, j));
    1.0 + 2.2 * low * low.sqrt() * smoothstep(60.0, 1500.0, discharge)
}

/// Smallest drop, in simulation units, that a river can make as one waterfall.
const FALL_MIN: f32 = 7.0;
/// Chance that a drop that large is a waterfall rather than a run of cascades.
const FALL_CHANCE: f32 = 0.4;
/// Farthest from a river's banks that the rock of its waterfall stands, in voxels, and
/// the distance over which it dies away to nothing.
const FALL_GORGE: f32 = m(12.0);
const FALL_GORGE_FADE: f32 = m(6.0);

/// How far the water drops, in simulation units, if the river leaving node `i` goes
/// over a waterfall on its way to the next node, or 0.
///
/// Where the simulated river falls steeply between two nodes it normally runs down a
/// series of pools. Some of those reaches instead hold the upper pool's level to the
/// midpoint between the nodes and drop the whole height there at once.
pub(crate) fn fall_drop(c: &Continent, i: usize) -> f32 {
    let candidate = |i: usize| {
        let r = c.rcv[i] as usize;
        if r == i || c.ocean[i] || c.ocean[r] || c.lake[i] != NO_LAKE || c.lake[r] != NO_LAKE || c.discharge[i] < MIN_RIVER_Q {
            return 0.0;
        }
        let drop = c.water_level[i] - c.water_level[r];
        let (x, z) = ((i % c.size) as i32, (i / c.size) as i32);
        if drop < FALL_MIN || unit(hash2(c.desc.seed ^ 0xfa11, x, z)) > FALL_CHANCE {
            return 0.0;
        }
        drop
    };
    // Never two in a row: the river needs a pool between them.
    if candidate(c.rcv[i] as usize) > 0.0 {
        return 0.0;
    }
    candidate(i)
}

/// The cliff a waterfall pours over: a face across the valley at the lip, which
/// follows the valley sides downstream as a short gorge and fades out within `radius`,
/// and within a few metres of the river's banks.
struct Fall {
    pos: Vec2,
    radius: f32,
    /// Natural ground height at the lip, in voxels.
    level: f32,
    /// Height of the drop, in voxels.
    height: f32,
    salt: u32,
    seed: u32,
}

impl Fall {
    fn at(c: &Continent, world_seed: u32, i: usize) -> Option<Fall> {
        if fall_drop(c, i) <= 0.0 {
            return None;
        }
        let r = c.rcv[i] as usize;
        let top = pool_level(c.desc.seed, river_level(c, i));
        let bottom = pool_level(c.desc.seed, river_level(c, r));
        let height = (top - bottom) as f32;
        if height < m(3.0) {
            return None;
        }
        let pos = (node(c, i) + node(c, r)) * 0.5;
        let cs = c.cell_size();
        let (level, _) = bicubic_slope(c, pos.x / cs - 0.5, pos.y / cs - 0.5);
        Some(Fall {
            pos,
            radius: m(24.0) + height * 1.5,
            level: level * OLD_VOXEL,
            height,
            salt: hash2(world_seed ^ 0xfa12, i as i32, 3),
            seed: world_seed,
        })
    }

    /// Cuts the face into a column `dist` voxels from the lip and `beside` voxels from
    /// the edge of the nearest river channel.
    fn cut(&self, dist: f32, beside: f32, slope: f32, wx: f64, wz: f64, ground: &mut f32) -> cliff::Part {
        // Only on sloping ground: on the flat the lift would raise a round plateau.
        let strength = (1.0 - smoothstep(self.radius * 0.5, self.radius, dist)) * smoothstep(0.2, 0.45, slope);
        // The face stands where the ground crosses the height of the lip, and on an open
        // hillside that line runs straight on across the slope, away from the water.
        // Left to the radius alone it stood as a long wall of rock out over the meadow
        // on either side, the two making a V far wider than the stream (#170). The rock
        // the water has cut into is beside the stream: a taller fall has a deeper gorge,
        // a little wider, but the face always dies away a few metres from the banks.
        let near = (m(2.0) + self.height * 0.2).min(FALL_GORGE - FALL_GORGE_FADE);
        let strength = strength * (1.0 - smoothstep(near, near + FALL_GORGE_FADE, beside));
        let half = self.height * 0.5;
        let face = cliff::Face {
            x: *ground - self.level,
            lo: -half * 1.5,
            hi: half * 1.6,
            height: self.height,
            ledge: 0.0,
            split: 0.5,
            lean: 0.0,
            salt: self.salt,
            seed: self.seed,
        };
        face.cut(strength, slope.max(0.35), wx, wz, ground)
    }
}

/// Where the river network's node for cell `i` sits, in continent-local voxels.
///
/// The simulation routes water between cell centres, in only 8 directions, which
/// leaves long dead-straight reaches. Land nodes are therefore moved: a little at
/// random, and further by a smooth drift shared with their neighbours, which bends
/// straight runs into meanders. Larger rivers, which have broad valley floors to
/// wander across, drift furthest.
pub(crate) fn node(c: &Continent, i: usize) -> Vec2 {
    let (x, z) = (i % c.size, i / c.size);
    let mut p = vec2(x as f32 + 0.5, z as f32 + 0.5);
    if !c.ocean[i] && c.lake[i] == NO_LAKE {
        let seed = c.desc.seed;
        let h = hash2(seed ^ 0x90de, x as i32, z as i32);
        p += vec2(unit(h) - 0.5, unit(h.rotate_left(16)) - 0.5) * 0.5;
        let size = smoothstep(40.0, 4000.0, c.discharge[i]);
        let drift = 0.35 + 1.25 * size;
        let (nx, nz) = (x as f64 / 4.5, z as f64 / 4.5);
        let swing = vec2(perlin2(seed ^ 0x3ea1, nx, nz), perlin2(seed ^ 0x3ea2, nx, nz)) * drift + sinuosity(c, i, size);
        // The swing stays on the valley floor: where it would carry the river up the
        // valley side, into ground standing well above the water, it is cut back, or the
        // river would run in a trench with a wall of rock along one bank.
        // Failing that it swings the other way, so the reach still bends.
        let level = c.water_level[i];
        let fits = |s: f32| grid_height(c, p + swing * s) - level <= SWING_RISE;
        let scale = [1.0, 0.75, 0.5, -0.5, 0.25, -0.25].into_iter().find(|&s| fits(s)).unwrap_or(0.0);
        p += swing * scale;
    }
    p * c.cell_size()
}

/// Highest the ground may stand above a river's water where a meander carries it,
/// in simulation units.
const SWING_RISE: f32 = 4.0;

/// Simulated ground height at `q`, in cells, interpolated between cell centres.
fn grid_height(c: &Continent, q: Vec2) -> f32 {
    let max = (c.size - 1) as f32;
    let (fx, fz) = ((q.x - 0.5).clamp(0.0, max), (q.y - 0.5).clamp(0.0, max));
    let (x0, z0) = ((fx as usize).min(c.size - 2), (fz as usize).min(c.size - 2));
    let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
    let h = |x: usize, z: usize| c.height[z * c.size + x];
    let a = h(x0, z0) + (h(x0 + 1, z0) - h(x0, z0)) * tx;
    let b = h(x0, z0 + 1) + (h(x0 + 1, z0 + 1) - h(x0, z0 + 1)) * tx;
    a + (b - a) * tz
}

/// A sideways swing, in cells, that turns the long straight runs the router leaves on
/// big rivers into meanders.
///
/// Routing on a grid follows one slope direction for as long as a valley does, so a
/// large river can run dead straight for hundreds of metres. This pushes each node
/// across the local direction of flow by low-frequency noise sampled at its position.
/// Nodes along one reach sample neighbouring points, so the swing is smooth along the
/// river, and a node's position stays a function of its own cell alone, so tributaries
/// and the river they join still meet. Water levels belong to the nodes and are
/// untouched, which keeps every river flowing downhill. `size` is 0 for brooks and 1
/// for the largest rivers.
fn sinuosity(c: &Continent, i: usize, size: f32) -> Vec2 {
    if size <= 0.0 {
        return Vec2::ZERO;
    }
    let (x, z) = (i % c.size, i / c.size);
    let cell = |j: usize| vec2((j % c.size) as f32, (j / c.size) as f32);
    // Direction of flow over the next couple of cells, so it turns gently.
    let r = c.rcv[i] as usize;
    let r2 = c.rcv[r] as usize;
    let ahead = cell(r2) - cell(i);
    let Some(dir) = ahead.try_normalize() else { return Vec2::ZERO };
    let side = vec2(-dir.y, dir.x);
    // Wavelength about 7 cells at the 1024 grid, scaled so it is the same distance
    // on the ground at any grid size.
    let k = 1024.0 / c.size as f64 / 7.0;
    let wave = perlin2(c.desc.seed ^ 0x3ea3, x as f64 * k, z as f64 * k)
        + 0.5 * perlin2(c.desc.seed ^ 0x3ea4, x as f64 * k * 2.3, z as f64 * k * 2.3);
    side * wave * SINUOSITY_CELLS * size * (c.size as f32 / 1024.0)
}


/// Ground height in voxels before rivers, cliffs or trails touch it, at position
/// `(fx, fz)` in the cell-centre grid and world voxel `(wx, wz)`; and the simulated
/// slope there in height units per cell.
fn natural_ground(c: &Continent, seed: u32, fx: f32, fz: f32, wx: f64, wz: f64) -> (f32, f32) {
    let (base, slope) = bicubic_slope(c, fx, fz);
    let base = base * OLD_VOXEL;
    // Fine relief the simulation grid cannot hold. Faded out at the waterline so
    // shores stay clean.
    let detail = fbm2(seed ^ 0xd1, wx / m64(44.8), wz / m64(44.8), 3, 2.0, 0.5) * m(2.08)
        + perlin2(seed ^ 0xd2, wx / m64(13.6), wz / m64(13.6)) * m(0.8)
        + perlin2(seed ^ 0xd3, wx / m64(5.6), wz / m64(5.6)) * m(0.44);
    (base + detail * ((base - m(0.4)).abs() / m(3.2)).clamp(0.12, 1.0), slope)
}

/// The ground at continent-local point `p` of `c` as the land lies before any river,
/// trail or settlement shaped it, in voxels (see `natural_ground`). With `fine` false,
/// without the relief finer than some 45 m: the lie of the land a long straight ditch
/// keeps its water level along (see `settlements::farmland::ditch`).
pub(crate) fn natural_at(c: &Continent, seed: u32, p: Vec2, fine: bool) -> f32 {
    let cs = c.cell_size();
    let max = (c.size - 1) as f32;
    let (fx, fz) = ((p.x / cs - 0.5).clamp(0.0, max), (p.y / cs - 0.5).clamp(0.0, max));
    let wx = c.desc.mx as f64 * MACRO_SIZE as f64 + p.x as f64;
    let wz = c.desc.mz as f64 * MACRO_SIZE as f64 + p.y as f64;
    if fine {
        return natural_ground(c, seed, fx, fz, wx, wz).0;
    }
    let base = bicubic_slope(c, fx, fz).0 * OLD_VOXEL;
    let detail = fbm2(seed ^ 0xd1, wx / m64(44.8), wz / m64(44.8), 3, 2.0, 0.5) * m(2.08);
    base + detail * ((base - m(0.4)).abs() / m(3.2)).clamp(0.12, 1.0)
}

/// Catmull-Rom interpolation of terrain height at a position in the cell-centre grid,
/// with the steepness of that smooth surface (height units per cell). The slope comes
/// from the same 16 samples, so it costs almost nothing extra.
fn bicubic_slope(c: &Continent, fx: f32, fz: f32) -> (f32, f32) {
    let (x1, z1) = (fx.floor() as isize, fz.floor() as isize);
    let (tx, tz) = (fx - x1 as f32, fz - z1 as f32);
    let weights = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        [
            -0.5 * t3 + t2 - 0.5 * t,
            1.5 * t3 - 2.5 * t2 + 1.0,
            -1.5 * t3 + 2.0 * t2 + 0.5 * t,
            0.5 * t3 - 0.5 * t2,
        ]
    };
    let derivatives = |t: f32| {
        let t2 = t * t;
        [
            -1.5 * t2 + 2.0 * t - 0.5,
            4.5 * t2 - 5.0 * t,
            -4.5 * t2 + 4.0 * t + 0.5,
            1.5 * t2 - t,
        ]
    };
    let (wx, wz) = (weights(tx), weights(tz));
    let dx = derivatives(tx);
    let dz = derivatives(tz);
    let max = c.size as isize - 1;
    let (mut sum, mut gx, mut gz) = (0.0, 0.0, 0.0);
    for j in 0..4 {
        let z = (z1 - 1 + j as isize).clamp(0, max) as usize;
        let (mut row, mut row_dx) = (0.0, 0.0);
        for i in 0..4 {
            let x = (x1 - 1 + i as isize).clamp(0, max) as usize;
            let h = c.height[z * c.size + x];
            row += h * wx[i];
            row_dx += h * dx[i];
        }
        sum += row * wz[j];
        gx += row_dx * wz[j];
        gz += row * dz[j];
    }
    (sum, gx.hypot(gz))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{continent::{SimConfig, generate}, macro_layout::cell_desc};

    /// Longest dead-straight stretch (in voxels) of any large river: how far the node
    /// chain runs while staying within `tol` voxels of one straight line.
    fn longest_straight(c: &Continent, min_q: f32, tol: f32) -> f32 {
        let mut best = 0.0f32;
        for i in 0..c.size * c.size {
            if c.ocean[i] || c.lake[i] != NO_LAKE || c.discharge[i] < min_q {
                continue;
            }
            // Only start where no larger river feeds in from upstream along the chain.
            let mut chain = vec![node(c, i)];
            let mut j = i;
            for _ in 0..400 {
                let r = c.rcv[j] as usize;
                if r == j || c.ocean[r] || c.lake[r] != NO_LAKE {
                    break;
                }
                chain.push(node(c, r));
                j = r;
            }
            let mut a = 0;
            for b in 2..chain.len() {
                // Shrink from the start until every point is within tol of chord a..b.
                loop {
                    let (pa, pb) = (chain[a], chain[b]);
                    let d = (pb - pa).normalize_or_zero();
                    let ok = chain[a..=b].iter().all(|q| {
                        let v = *q - pa;
                        (v.x * d.y - v.y * d.x).abs() <= tol
                    });
                    if ok || a + 2 > b {
                        break;
                    }
                    a += 1;
                }
                best = best.max((chain[b] - chain[a]).length());
            }
        }
        best
    }

    /// Distributaries fan out: every stretch of every channel of a delta heads out to
    /// sea, no two of its channels cross, each crosses open water and is cut all the
    /// way, no two fans overlap, and a column of a fan is the same whatever area it is
    /// sampled with. Nor does one river's mouth run across another's.
    #[test]
    fn distributaries_fan_out_to_sea_without_crossing() {
        // Whether segments a-b and c-d cross at a point inside both.
        let crosses = |a: Vec2, b: Vec2, c: Vec2, d: Vec2| {
            let side = |p: Vec2, q: Vec2, r: Vec2| (q - p).perp_dot(r - p);
            side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
        };
        let (mut fans, mut branches, mut wet, mut cut) = (0, 0, 0, 0);
        let (mut winding, mut reaches) = (0, Vec::new());
        for seed in [1u32, 7] {
            let c = generate(cell_desc(seed, 0, 0), SimConfig { size: 1024 });
            let deltas: Vec<coast::Delta> = (0..c.size * c.size).filter_map(|i| coast::Delta::at(&c, seed, i)).collect();
            // Each river's channel out to sea, a little short of its end: where one
            // joins another it ends on the other's centreline.
            let mouths: Vec<(Vec2, Vec2)> = (0..c.size * c.size)
                .filter(|&i| !c.ocean[i] && c.ocean[c.rcv[i] as usize] && c.discharge[i] >= MIN_RIVER_Q)
                .map(|i| {
                    let exit = (node(&c, i) + node(&c, c.rcv[i] as usize)) * 0.5;
                    (exit, exit + (mouth_end(&c, i) - exit) * 0.97)
                })
                .collect();
            for (n, a) in mouths.iter().enumerate() {
                for b in &mouths[n + 1..] {
                    assert!(!crosses(a.0, a.1, b.0, b.1), "the river mouths at {} and {} cross", a.0, b.0);
                }
            }
            for (n, d) in deltas.iter().enumerate() {
                fans += 1;
                for other in &deltas[n + 1..] {
                    assert!((other.pos - d.pos).length() >= other.radius + d.radius, "fans at {} and {} overlap", d.pos, other.pos);
                }
                let channels = d.channels();
                branches += channels.len() - 1;
                for (k, channel) in channels.iter().enumerate() {
                    for w in channel.windows(2) {
                        let heading = (w[1] - w[0]).normalize().dot(d.seaward());
                        assert!(heading > 0.6, "channel {k} of the delta at {} heads {heading} seaward", d.pos);
                    }
                    // A branch touches the main channel where it leaves it, and nothing after.
                    for (j, other) in channels.iter().enumerate().skip(k + 1) {
                        for (ia, a) in channel.windows(2).enumerate() {
                            for (ib, b) in other.windows(2).enumerate() {
                                if k == 0 && ib == 0 {
                                    assert!(ia == 0);
                                    continue;
                                }
                                assert!(!crosses(a[0], a[1], b[0], b[1]), "channels {k} and {j} of the delta at {} cross", d.pos);
                            }
                        }
                    }
                }
                for channel in &channels[1..] {
                    // It leaves the main channel beyond the apex and ends further out than it began.
                    let (first, last) = (channel[0], channel[channel.len() - 1]);
                    assert!((first - d.pos).dot(d.seaward()) > 0.0);
                    assert!((last - d.pos).length() > d.radius);
                    reaches.push((last - d.pos).length() / d.radius);
                    // It winds: it bends one way and then the other, and strays from the
                    // straight line between its ends.
                    let turns: Vec<f32> = channel.windows(3).map(|w| (w[1] - w[0]).angle_to(w[2] - w[1])).collect();
                    let mut bends = 0;
                    let mut swung = 0.0f32;
                    let mut run = 0.0f32;
                    for &t in &turns {
                        // A bend is a stretch turning one way by more than 0.15 radians in all.
                        if t * run < 0.0 {
                            run = 0.0;
                        }
                        let before = run.abs();
                        run += t;
                        if before <= 0.15 && run.abs() > 0.15 {
                            bends += 1;
                        }
                        swung += t.abs();
                    }
                    let chord = last - first;
                    let stray = channel.iter().map(|&q| chord.perp_dot(q - first).abs() / chord.length()).fold(0.0, f32::max);
                    if bends >= 2 && swung > 0.5 && stray > m(0.6) {
                        winding += 1;
                    }
                    // However it winds, it never doubles back on itself.
                    assert!(turns.iter().all(|t| t.abs() < 0.5), "a branch of the delta at {} turns sharply", d.pos);
                    for w in channel.windows(2) {
                        for q in [w[0], (w[0] + w[1]) * 0.5] {
                            if (q - d.pos).length() > d.radius * 1.2 {
                                continue;
                            }
                            assert!(coast_ground(&c, q).is_some_and(|g| g < 0.0), "a branch of the delta at {} runs over land at {q}", d.pos);
                            let (x, z) = (q.x as i32, q.y as i32);
                            let col = Sampler::new(&c, seed, x, z, 1).column(x, z);
                            cut += 1;
                            assert!(col.ground < 0.0, "a branch of the delta at {} is blocked at {q}: ground {}", d.pos, col.ground);
                            if col.water == Some(0) {
                                wet += 1;
                            }
                        }
                    }
                }
                // Across the fan and the estuary round it, columns agree between samplers
                // of different areas.
                for k in 0..32 {
                    let a = k as f32 * 0.8;
                    let q = d.pos + Vec2::from_angle(a) * (d.radius * 1.6 * (1 + k % 4) as f32 / 4.0);
                    let (x, z) = (q.x as i32, q.y as i32);
                    let (near, wide) = (Sampler::new(&c, seed, x, z, 1).column(x, z), Sampler::new(&c, seed, x - 50, z - 13, 64).column(x, z));
                    assert!(near.ground == wide.ground && near.cover == wide.cover && near.water == wide.water, "column {x},{z} differs between samplers");
                }
            }
        }
        let (short, long) = reaches.iter().fold((f32::MAX, 0.0f32), |(lo, hi), &r| (lo.min(r), hi.max(r)));
        eprintln!("{fans} deltas, {branches} distributaries, {winding} of them winding, reaching {short:.2} to {long:.2} fan radii, {wet}/{cut} points along them under water");
        assert!(fans >= 20, "only {fans} deltas");
        assert!(branches >= fans, "only {branches} distributaries on {fans} deltas");
        // Distributaries wind and differ in length rather than running out as straight spokes (#98).
        assert!(winding * 5 >= branches * 4, "only {winding} of {branches} distributaries wind");
        assert!(long - short > 0.2, "distributaries all reach {short:.2} to {long:.2} fan radii");
        assert!(wet * 10 >= cut * 9, "{wet}/{cut} distributary points under water");
    }

    #[test]
    fn springs_hold_water() {
        let c = generate(cell_desc(7, 0, 0), SimConfig { size: 1024 });
        let springs: Vec<Spring> = (0..c.size * c.size).filter_map(|i| Spring::at(&c, 7, i)).collect();
        eprintln!("{} springs", springs.len());
        assert!(springs.len() > 20, "only {} springs", springs.len());
        let (mut wet, mut checked, mut rims) = (0, 0, 0);
        for sp in springs.iter().step_by((springs.len() / 40).max(1)) {
            let (x, z) = (sp.pos.x as i32, sp.pos.y as i32);
            let s = Sampler::new(&c, 7, x - 8, z - 8, 17);
            assert!(!s.springs().is_empty());
            let col = s.column(x, z);
            checked += 1;
            if col.water.is_some_and(|w| col.ground < w as f32 - 1.0) {
                wet += 1;
            }
            // Just outside the water the rim stands at least as high as the pool's edge.
            for a in 0..8 {
                let ang = a as f32 * std::f32::consts::TAU / 8.0;
                let q = sp.pos + Vec2::from_angle(ang) * (sp.radius + 0.5);
                let col = s.column(q.x as i32, q.y as i32);
                if col.cover == Cover::Spring {
                    rims += 1;
                    assert!(col.ground >= sp.water as f32 - 1.0, "rim at {} below pool {}", col.ground, sp.water);
                }
            }
        }
        eprintln!("{wet}/{checked} springs hold water at the centre, {rims} rim columns");
        assert!(wet * 10 >= checked * 8, "{wet}/{checked} springs hold water");
        assert!(rims > 0);
    }

    #[test]
    fn a_river_leaving_over_the_edge_of_the_grid_has_no_piece_from_its_last_node() {
        // Seed 66's continent at -1,-2 has a range running out over its edge, and water
        // leaving with it. Asking for the pieces of a node on the edge, as the far view
        // does of every node, once looked for feeders off the grid and panicked.
        let c = generate(cell_desc(66, -1, -2), SimConfig { size: 256 });
        let n = c.size;
        let edge = |i: usize| i % n == 0 || i / n == 0 || i % n == n - 1 || i / n == n - 1;
        let leaving: Vec<usize> = (0..n * n).filter(|&i| edge(i) && !c.ocean[i] && c.discharge[i] >= MIN_RIVER_Q).collect();
        assert!(!leaving.is_empty(), "no river leaves this continent over its edge");
        let mut pieces = Vec::new();
        for i in leaving {
            add_pieces(&c, i, &mut pieces);
        }
        assert!(pieces.is_empty());
    }

    #[test]
    fn rivers_do_not_run_straight_for_long() {
        let c = generate(cell_desc(7, 0, 0), SimConfig { size: 1024 });
        let straight = longest_straight(&c, 4000.0, m(5.0));
        eprintln!("longest straight reach: {straight} voxels = {} m", straight / m(1.0));
        assert!(straight < m(190.0), "straight reach {straight}");
    }

    #[test]
    fn cliffs_stand_on_some_steep_ground_with_scree_and_never_on_gentle_ground() {
        let c = generate(cell_desc(7, 0, 0), SimConfig { size: 1024 });
        let cs = c.cell_size();
        let slope = |i: usize| {
            let gx = (c.height[i + 1] - c.height[i - 1]) * OLD_VOXEL / (2.0 * cs);
            let gz = (c.height[i + c.size] - c.height[i - c.size]) * OLD_VOXEL / (2.0 * cs);
            gx.hypot(gz)
        };
        let mut sites: Vec<(f32, usize)> = Vec::new();
        for z in (8..c.size - 8).step_by(6) {
            for x in (8..c.size - 8).step_by(6) {
                let i = z * c.size + x;
                if !c.ocean[i] && c.height[i] * OLD_VOXEL > m(10.0) {
                    sites.push((slope(i), i));
                }
            }
        }
        sites.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        let count = |i: usize| {
            let (lx, lz) = ((i % c.size) as f32 * cs, (i / c.size) as f32 * cs);
            let (lx, lz) = (lx as i32, lz as i32);
            let s = Sampler::new(&c, 7, lx - 32, lz - 32, 64);
            let (mut cliff, mut scree) = (0, 0);
            for dz in -32..32 {
                for dx in -32..32 {
                    let col = s.column(lx + dx, lz + dz);
                    match col.cover {
                        Cover::Cliff => {
                            assert!(col.ground > m(5.0), "cliff down at the shore");
                            cliff += 1;
                        }
                        Cover::Scree => scree += 1,
                        _ => {}
                    }
                }
            }
            (cliff, scree)
        };
        let steep: Vec<(i32, i32)> = sites.iter().take(300).map(|s| count(s.1)).collect();
        let cliffed = steep.iter().filter(|s| s.0 > 0).count();
        let scree: i32 = steep.iter().map(|s| s.1).sum();
        eprintln!("{cliffed} of {} steep sites have a cliff; {scree} scree columns", steep.len());
        // Cliffs are features: some of the steepest ground has them, most does not.
        assert!(cliffed >= 15, "too few cliffs: {cliffed}");
        assert!(cliffed * 2 < steep.len(), "cliffs cover most steep ground: {cliffed}");
        assert!(scree > 100, "no scree at the foot of cliffs: {scree}");
        let gentle: Vec<(f32, (i32, i32))> = sites.iter().rev().take(300).map(|s| (s.0, count(s.1))).filter(|g| g.1 != (0, 0)).collect();
        // Waterfalls and small ravines cut through gentle ground, but only here and there.
        assert!(gentle.len() <= 15, "cliffs or scree on gentle ground: {gentle:?}");
    }

    /// Prints the spread of inland cliff face heights, and places to look at faces
    /// from: `cargo test --release -p worldgen inland_cliff_heights -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn inland_cliff_heights() {
        let c = generate(cell_desc(7, 0, 0), SimConfig { size: 1024 });
        let cs = c.cell_size();
        let natural = |x: i32, z: i32| {
            let (fx, fz) = ((x as f32 + 0.5) / cs - 0.5, (z as f32 + 0.5) / cs - 0.5);
            let (g, slope) = natural_ground(&c, 7, fx, fz, x as f64, z as f64);
            (g, slope * OLD_VOXEL / cs)
        };
        let mut faces: Vec<(f32, i32, i32)> = Vec::new();
        for z in (64..MACRO_SIZE - 64).step_by(12) {
            for x in (64..MACRO_SIZE - 64).step_by(12) {
                let i = (z / 64) as usize * c.size + (x / 64) as usize;
                if c.ocean[i] || c.lake[i] != NO_LAKE {
                    continue;
                }
                let (mut g, slope) = natural(x, z);
                if let cliff::Part::Face(h) = cliff::apply(7, slope, x as f64, z as f64, &mut g, |_| 1.0) {
                    faces.push((h, x, z));
                }
            }
        }
        faces.sort_by(|a, b| b.0.total_cmp(&a.0));
        let pct = |p: f32| faces[(faces.len() as f32 * p) as usize].0 / m(1.0);
        eprintln!(
            "{} face samples: max {:.1} m, p1 {:.1}, p10 {:.1}, median {:.1}, p90 {:.1}",
            faces.len(),
            pct(0.0),
            pct(0.01),
            pct(0.1),
            pct(0.5),
            pct(0.9)
        );
        // Places to stand and look at faces of several heights.
        for q in [0.0, 0.01, 0.05, 0.1, 0.2, 0.3, 0.5] {
            let (h, x, z) = faces[(faces.len() as f32 * q) as usize];
            // Downhill, to stand below the face looking up at it.
            let (dx, dz) = (natural(x + 8, z).0 - natural(x - 8, z).0, natural(x, z + 8).0 - natural(x, z - 8).0);
            let len = dx.hypot(dz).max(1e-3);
            let (ux, uz) = (-dx / len, -dz / len);
            let (cx, cz) = (x + (ux * 110.0) as i32, z + (uz * 110.0) as i32);
            let yaw = (-uz).atan2(-ux).to_degrees();
            eprintln!("  {:.1} m face at {x},{z}: --over {cx},{cz},12 --look {yaw:.0},12", h / m(1.0));
        }
    }


    /// Prints how much of the land and of the steep land is cliff, and where the most
    /// cliff is: `cargo test --release -p worldgen cliff_survey -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn cliff_survey() {
        let c = generate(cell_desc(7, 0, 0), SimConfig { size: 1024 });
        const STRIDE: i32 = 16;
        const TILE: i32 = 1024;
        let (mut land, mut steep, mut cliff, mut steep_cliff, mut scree) = (0, 0, 0, 0, 0);
        let mut tiles: Vec<(i32, i32, i32)> = Vec::new();
        let mut faces: Vec<(f32, i32, i32, i32, i32)> = Vec::new();
        let span = MACRO_SIZE;
        for tz in (0..span).step_by(TILE as usize) {
            for tx in (0..span).step_by(TILE as usize) {
                let s = Sampler::new(&c, 7, tx, tz, TILE);
                let mut here = 0;
                for z in (tz..tz + TILE).step_by(STRIDE as usize) {
                    for x in (tx..tx + TILE).step_by(STRIDE as usize) {
                        let i = (z / 64) as usize * c.size + (x / 64) as usize;
                        if c.ocean[i] {
                            continue;
                        }
                        let col = s.column(x, z);
                        let (_, sl) = bicubic_slope(&c, x as f32 / 64.0 - 0.5, z as f32 / 64.0 - 0.5);
                        let is_steep = sl * OLD_VOXEL / 64.0 > 0.55 && col.ground > m(8.0);
                        land += 1;
                        steep += is_steep as i32;
                        match col.cover {
                            Cover::Cliff => {
                                cliff += 1;
                                steep_cliff += is_steep as i32;
                                here += 1;
                                // The drop in front of this face, and which way it looks.
                                let mut best = (0.0f32, 0, 0);
                                for (dx, dz) in [(8, 0), (-8, 0), (0, 8), (0, -8), (6, 6), (-6, 6), (6, -6), (-6, -6)] {
                                    let d = col.ground - s.column(x + dx, z + dz).ground;
                                    if d > best.0 {
                                        best = (d, dx, dz);
                                    }
                                }
                                faces.push((best.0, x, z, best.1, best.2));
                            }
                            Cover::Scree => scree += 1,
                            _ => {}
                        }
                    }
                }
                if here > 0 {
                    tiles.push((here, tx + TILE / 2, tz + TILE / 2));
                }
            }
        }
        eprintln!(
            "land {land}, steep {steep} ({:.1}%), cliff {cliff} ({:.2}% of land, {:.1}% of steep), scree {scree}",
            steep as f32 / land as f32 * 100.0,
            cliff as f32 / land as f32 * 100.0,
            steep_cliff as f32 / steep.max(1) as f32 * 100.0
        );
        tiles.sort_by_key(|t| -t.0);
        for t in tiles.iter().take(8) {
            eprintln!("  tile {},{}: {}", t.1, t.2, t.0);
        }
        // Small ravines: how many open per square kilometre, and a few to look at.
        let s = Sampler::new(&c, 7, 0, 0, MACRO_SIZE);
        let land = (0..c.size * c.size).filter(|&i| !c.ocean[i]).count() as f32 * (c.cell_size() / m(1000.0)).powi(2);
        eprintln!("{} small ravines on {land:.0} km² of land ({:.2} per km²)", s.ravines().len(), s.ravines().len() as f32 / land);
        for r in s.ravines().iter().step_by((s.ravines().len() / 8).max(1)).take(8) {
            eprintln!("  ravine at {:.0},{:.0}  {:.0} m long, {:.0} m deep", r.centre.x, r.centre.y, r.half_len * 2.0 / m(1.0), r.depth / m(1.0));
        }
        // Trails that run into a cliff (the trail is levelled through it).
        let mut c = c;
        c.trails = crate::trails::build(&c, 7);
        let (mut on_trail, mut trail_cliff) = (0, Vec::new());
        for line in &c.trails.lines {
            for p in line.iter().step_by(4) {
                let (x, z) = (p.x as i32, p.y as i32);
                let s = Sampler::new(&c, 7, x - 6, z - 6, 13);
                on_trail += 1;
                let near = (-6..=6).step_by(3).any(|dz| (-6..=6).step_by(3).any(|dx| s.column(x + dx, z + dz).cover == Cover::Cliff));
                if near {
                    trail_cliff.push((x, z));
                }
            }
        }
        eprintln!("trail points {on_trail}, near a cliff {}: {:?}", trail_cliff.len(), &trail_cliff[..trail_cliff.len().min(6)]);
        // Waterfalls over a lip: how many, how tall, and the biggest few.
        let mut falls: Vec<(f32, usize)> = (0..c.size * c.size)
            .filter_map(|i| Fall::at(&c, 7, i).map(|f| (f.height, i)))
            .collect();
        falls.sort_by(|a, b| b.0.total_cmp(&a.0));
        let fp = |p: f32| falls.get((falls.len() as f32 * p) as usize).map_or(0.0, |f| f.0 / m(1.0));
        eprintln!("{} waterfalls: p10 {:.1} m, median {:.1} m, p90 {:.1} m", falls.len(), fp(0.1), fp(0.5), fp(0.9));
        for &(h, i) in falls.iter().step_by((falls.len() / 8).max(1)).take(8) {
            let r = c.rcv[i] as usize;
            let (a, b) = (node(&c, i), node(&c, r));
            let p = (a + b) * 0.5;
            let d = (b - a).normalize();
            eprintln!(
                "  fall {:.0} m at {:.0},{:.0}  downstream {:.2},{:.2}  q {:.0}",
                h / m(1.0),
                p.x,
                p.y,
                d.x,
                d.y,
                c.discharge[i]
            );
        }
        // Face heights, and the tallest faces at least 300 m apart.
        faces.sort_by(|a, b| b.0.total_cmp(&a.0));
        let pct = |p: f32| faces.get((faces.len() as f32 * p) as usize).map_or(0.0, |f| f.0 / m(1.0));
        eprintln!("face drop over 3.2 m: p10 {:.1} m, median {:.1} m, p90 {:.1} m", pct(0.1), pct(0.5), pct(0.9));
        let mut picked: Vec<(f32, i32, i32, i32, i32)> = Vec::new();
        for f in &faces {
            if picked.iter().all(|p| ((p.1 - f.1) as f32).hypot((p.2 - f.2) as f32) > m(300.0)) {
                picked.push(*f);
                // Yaw of the direction from the drop back to the face: where to look from.
                let yaw = (-(f.4 as f32)).atan2(-(f.3 as f32)).to_degrees();
                eprintln!("  face {:.0} m at {},{}  drop toward {},{}  look yaw {yaw:.0}", f.0 / m(1.0), f.1, f.2, f.3, f.4);
                if picked.len() == 12 {
                    break;
                }
            }
        }
    }

    /// Samples the land just beyond the banks of every `step`th river node, out to
    /// 20 m from the channel, and measures how far each column has been dug below
    /// both its natural height and the river's water: the valley floor carved out
    /// beside the water. Returns (the deepest as (depth, x, z, cover), samples dug
    /// deeper than 2 m, samples). With `unguarded`, also collects the samples that
    /// cliffs would dig that deep if they ignored the river, as
    /// they used to.
    fn bank_cuts(seed: u32, step: usize, mut unguarded: Option<&mut Vec<(f32, i32, i32, Cover)>>) -> (Vec<(f32, i32, i32, Cover)>, usize, usize) {
        let c = generate(cell_desc(seed, 0, 0), SimConfig { size: 1024 });
        let cs = c.cell_size();
        let (mut worst, mut deep, mut total) = (Vec::new(), 0, 0);
        for i in (0..c.size * c.size).step_by(step) {
            if c.ocean[i] || c.lake[i] != NO_LAKE || c.discharge[i] < MIN_RIVER_Q {
                continue;
            }
            let r = c.rcv[i] as usize;
            if r == i || c.ocean[r] || c.lake[r] != NO_LAKE {
                continue;
            }
            // Smooth water level between the two nodes, in voxels; the lower one, so a
            // drop between them does not count as digging.
            let level = river_level(&c, i).min(river_level(&c, r)) * OLD_VOXEL;
            if level < m(4.0) {
                continue;
            }
            let (a, b) = (node(&c, i), node(&c, r));
            let mid = (a + b) * 0.5;
            let Some(dir) = (b - a).try_normalize() else { continue };
            let side = vec2(-dir.y, dir.x);
            let hw = Continent::river_width(c.discharge[i]) * OLD_VOXEL * 0.5;
            let s = Sampler::new(&c, seed, mid.x as i32 - 96, mid.y as i32 - 96, 192);
            for sign in [-1.0f32, 1.0] {
                for k in 0..10 {
                    let sd = bank_width(hw) + m(1.0) + k as f32 * m(2.0);
                    if sd > m(20.0) {
                        break;
                    }
                    let q = mid + side * sign * (hw + sd);
                    let (lx, lz) = (q.x as i32, q.y as i32);
                    let col = s.column(lx, lz);
                    // Only the land beside this river: not another channel's banks, a
                    // lake, or a trail cut into the slope.
                    if col.river < sd - m(1.0) || col.water_surface().is_some() || col.clear < m(6.0) {
                        continue;
                    }
                    let (fx, fz) = ((lx as f32 + 0.5) / cs - 0.5, (lz as f32 + 0.5) / cs - 0.5);
                    let (natural, slope) = natural_ground(&c, seed, fx, fz, lx as f64, lz as f64);
                    let dug = natural.min(level) - col.ground;
                    total += 1;
                    if dug > m(2.0) {
                        deep += 1;
                        worst.push((dug, lx, lz, col.cover));
                    }
                    if let Some(unguarded) = unguarded.as_mut() {
                        // What cliffs that ignore the river would do here.
                        let mut g = natural;
                        let part = cliff::apply(seed, slope * OLD_VOXEL / cs, lx as f64, lz as f64, &mut g, |_| 1.0);
                        let dug = natural.min(level) - g;
                        if dug > m(2.0) {
                            let cover = if part == cliff::Part::None { Cover::Land } else { Cover::Cliff };
                            unguarded.push((dug, lx, lz, cover));
                        }
                    }
                }
            }
        }
        worst.sort_by(|a, b| b.0.total_cmp(&a.0));
        (worst, deep, total)
    }

    /// Every waterfall's cliff column that the waterfall alone put there, as
    /// (distance from the nearest channel's edge, x, z), the farthest first.
    fn fall_cliffs(seed: u32) -> Vec<(f32, i32, i32)> {
        let c = generate(cell_desc(seed, 0, 0), SimConfig { size: 1024 });
        let mut out = Vec::new();
        for i in 0..c.size * c.size {
            let Some(f) = Fall::at(&c, seed, i) else { continue };
            let r = f.radius as i32;
            let (x0, z0) = (f.pos.x as i32 - r, f.pos.y as i32 - r);
            let with = Sampler::new(&c, seed, x0, z0, 2 * r);
            let mut without = Sampler::new(&c, seed, x0, z0, 2 * r);
            without.falls.clear();
            for z in z0..z0 + 2 * r {
                for x in x0..x0 + 2 * r {
                    let p = vec2(x as f32 + 0.5, z as f32 + 0.5);
                    if (p - f.pos).length() > f.radius || with.column(x, z).cover != Cover::Cliff || without.column(x, z).cover == Cover::Cliff {
                        continue;
                    }
                    out.push((with.river_beside(p).map_or(f32::MAX, |b| b.0), x, z));
                }
            }
        }
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out
    }

    /// A waterfall's rock stands beside its stream. The face across the valley at the
    /// lip once ran on along the height of the lip as far as the fall's radius, so on an
    /// open slope two straight walls of rock stood out across the meadow from the
    /// stream, in a V far wider than it (#170).
    #[test]
    fn waterfall_cliffs_stay_beside_the_stream() {
        let out = fall_cliffs(7);
        eprintln!("{} waterfall cliff columns; farthest from the banks {:?}", out.len(), &out[..out.len().min(5)]);
        assert!(out.len() > 1000, "too few waterfall cliffs to tell: {}", out.len());
        assert!(out.iter().all(|o| o.0 <= FALL_GORGE), "waterfall cliff out across the land: {:?}", &out[..out.len().min(8)]);
    }

    /// The land back from the banks falls past a waterfall as the valley does. The banks
    /// once rose from the river's own level all the way out, and that steps at the lip,
    /// so a straight wall of earth as high as the fall ran out across the valley floor
    /// from either side of it, square to the stream (#170). This compares the ground
    /// just above and just below that line, with the waterfall's own rock left out,
    /// against how the natural ground falls there.
    #[test]
    fn no_wall_runs_out_from_a_waterfall_across_the_valley() {
        let seed = 7;
        let c = generate(cell_desc(seed, 0, 0), SimConfig { size: 1024 });
        let cs = c.cell_size();
        let natural = |x: i32, z: i32| {
            let (fx, fz) = ((x as f32 + 0.5) / cs - 0.5, (z as f32 + 0.5) / cs - 0.5);
            natural_ground(&c, seed, fx, fz, x as f64, z as f64).0
        };
        let (mut falls, mut samples, mut steps) = (0, 0, Vec::new());
        for i in 0..c.size * c.size {
            let Some(f) = Fall::at(&c, seed, i) else { continue };
            let r = c.rcv[i] as usize;
            let Some(dir) = (node(&c, r) - node(&c, i)).try_normalize() else { continue };
            let side = vec2(-dir.y, dir.x);
            let hw = Continent::river_width(c.discharge[i]) * OLD_VOXEL * 0.5;
            let mut s = Sampler::new(&c, seed, f.pos.x as i32 - 96, f.pos.y as i32 - 96, 192);
            s.falls.clear();
            falls += 1;
            for sign in [-1.0f32, 1.0] {
                for k in 0..7 {
                    let q = f.pos + side * sign * (hw + m(7.0) + k as f32 * m(2.0));
                    let (up, down) = (q - dir * 3.0, q + dir * 3.0);
                    let (up, down) = ((up.x as i32, up.y as i32), (down.x as i32, down.y as i32));
                    let (a, b) = (s.column(up.0, up.1), s.column(down.0, down.1));
                    // Only the land beside this river: not another channel's banks, water,
                    // or a trail cut into the slope.
                    if [&a, &b].iter().any(|col| col.river < m(6.0) || col.water_surface().is_some() || col.clear < m(6.0)) {
                        continue;
                    }
                    // And only the banks of the river close above and below the lip.
                    // Inside a tight bend the land is nearest a reach further up or down
                    // the river, whose own level it rises from, as it always has.
                    let by_lip = |(x, z): (i32, i32)| {
                        let p = vec2(x as f32 + 0.5, z as f32 + 0.5);
                        let sd = |pc: &Piece| {
                            let (d, t, _) = pc.nearest(p);
                            (d - pc.half_width(t), t)
                        };
                        let nearest = s.pieces.iter().filter(|pc| pc.near(p, 0.0)).min_by(|u, v| sd(u).0.total_cmp(&sd(v).0));
                        nearest.is_some_and(|pc| {
                            let t = sd(pc).1;
                            (pc.nodes[1] == i && pc.nodes[2] == r && t > 0.5) || (pc.nodes[0] == i && pc.nodes[1] == r && t < 0.5)
                        })
                    };
                    if !by_lip(up) || !by_lip(down) {
                        continue;
                    }
                    samples += 1;
                    let step = (a.ground - b.ground) - (natural(up.0, up.1) - natural(down.0, down.1));
                    steps.push((step.abs(), up.0, up.1, f.height));
                }
            }
        }
        steps.sort_by(|a, b| b.0.total_cmp(&a.0));
        let high = steps.iter().filter(|s| s.0 > m(1.2)).count();
        eprintln!("{falls} waterfalls, {samples} samples beside them, {high} steps over 1.2 m; highest {:?}", &steps[..steps.len().min(6)]);
        assert!(samples > 200, "too few samples: {samples}");
        // With the walls, over a third of the samples stepped, some by 10 m. The few
        // steps left are under 2 m, from the rest of the shaping of the land there.
        assert!(high * 50 <= samples, "{high} of {samples} steps: {:?}", &steps[..steps.len().min(8)]);
        assert!(steps.first().is_none_or(|s| s.0 < m(2.4)), "a wall {:?}", steps.first());
    }

    #[test]
    fn ground_beside_rivers_is_not_dug_below_the_water() {
        let (worst, deep, total) = bank_cuts(7, 5, None);
        eprintln!("{deep} of {total} samples beside rivers dug over 2 m below the water; worst {:?}", worst.first());
        assert!(total > 2000, "too few samples: {total}");
        // Cliffs, falls and ravines all leave the valley floor alone. A few
        // samples land where two rivers' banks meet, or on a trail's shoulder.
        assert!(deep * 500 <= total, "{deep} of {total} dug below the river: {:?}", &worst[..worst.len().min(8)]);
        assert!(worst.first().is_none_or(|w| w.0 < m(6.0)), "dug {:?}", worst.first());
    }

    /// Prints the deepest cuts beside rivers:
    /// `cargo test --release -p worldgen bank_cut_survey -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bank_cut_survey() {
        for seed in [1, 3, 7] {
            let mut unguarded = Vec::new();
            let (worst, deep, total) = bank_cuts(seed, 2, Some(&mut unguarded));
            unguarded.sort_by(|a, b| b.0.total_cmp(&a.0));
            eprintln!(
                "seed {seed}: {deep} of {total} samples beside rivers dug over 2 m below the water ({} if cliffs and ravines ignored the river)",
                unguarded.len()
            );
            for (name, list) in [("now", &worst), ("unguarded", &unguarded)] {
                let mut picked: Vec<(f32, i32, i32, Cover)> = Vec::new();
                for w in list {
                    if picked.iter().all(|p| ((p.1 - w.1) as f32).hypot((p.2 - w.2) as f32) > m(200.0)) {
                        picked.push(*w);
                        eprintln!("  {name}: dug {:.1} m at {},{} ({:?})", w.0 / m(1.0), w.1, w.2, w.3);
                        if picked.len() == 8 {
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Lists springs, falls, deltas, lake inflows, tall banks and stone bridges with
    /// world coordinates, for screenshots:
    /// `SURVEY=seed,mx,mz cargo test --release -p worldgen water_survey -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn water_survey() {
        let arg = std::env::var("SURVEY").unwrap_or_else(|_| "1,0,0".into());
        let v: Vec<i32> = arg.split(',').map(|s| s.parse().unwrap()).collect();
        let (seed, mx, mz) = (v[0] as u32, v[1], v[2]);
        let w = crate::world::GameWorld::new(seed);
        let c = w.continent(mx, mz);
        let (ox, oz) = (mx * MACRO_SIZE, mz * MACRO_SIZE);
        let at = |p: Vec2| (p.x as i32 + ox, p.y as i32 + oz);
        let biome = |p: Vec2| Sampler::new(&c, seed, p.x as i32, p.y as i32, 1).column(p.x as i32, p.y as i32);
        let mut n = 0;
        for i in 0..c.size * c.size {
            if let Some(s) = Spring::at(&c, seed, i) {
                n += 1;
                if n % 40 == 0 {
                    let col = biome(s.pos);
                    eprintln!("spring {:?} r {:.1} water {} ground {:.1} {:?}", at(s.pos), s.radius, s.water, col.ground, col.biome);
                }
            }
        }
        eprintln!("{n} springs");
        let mut k = 0;
        for i in 0..c.size * c.size {
            if let Some(f) = Fall::at(&c, seed, i) {
                k += 1;
                if k % 10 == 0 {
                    eprintln!("fall {:?} height {:.1} level {:.1}", at(f.pos), f.height, f.level);
                }
            }
            if let Some(d) = coast::Delta::at(&c, seed, i) {
                eprintln!("delta {:?} q {:.0} width {:.1} {:?}", at(d.pos), c.discharge[i], d.width, biome(d.pos).biome);
            }
            let r = c.rcv[i] as usize;
            if !c.ocean[i] && c.lake[i] == NO_LAKE && c.discharge[i] > 400.0 && c.lake[r] != NO_LAKE && i % 3 == 0 {
                let p = (node(&c, i) + node(&c, r)) * 0.5;
                eprintln!("lake inflow {:?} q {:.0} level {:.1} lake {}", at(p), c.discharge[i], river_level(&c, i), pool_level(c.desc.seed, c.lake[r]));
            }
            if c.lake[i] != NO_LAKE
                && c.discharge[i] >= MIN_RIVER_Q
                && pool_level(c.desc.seed, river_level(&c, i)) > pool_level(c.desc.seed, c.lake[i])
                && i % 4 == 0
            {
                let p = node(&c, i);
                let col = biome(p);
                eprintln!("raised river in lake {:?} river {} lake {} column water {:?} ground {:.1} {:?}", at(p), pool_level(c.desc.seed, river_level(&c, i)), pool_level(c.desc.seed, c.lake[i]), col.water, col.ground, col.biome);
            }
            if !c.ocean[i] && c.ocean[r] && c.discharge[i] > 150.0 && c.discharge[i] < 1500.0 && i % 2 == 0 {
                let p = (node(&c, i) + node(&c, r)) * 0.5;
                eprintln!("mouth {:?} q {:.0} {:?}", at(p), c.discharge[i], biome(p).biome);
            }
        }
        // Rivers running well below the land just beside them, where banks were walls.
        let cs = c.cell_size();
        let mut walls = 0;
        for i in (0..c.size * c.size).step_by(7) {
            let r = c.rcv[i] as usize;
            if c.ocean[i] || c.ocean[r] || c.lake[i] != NO_LAKE || c.discharge[i] < 100.0 {
                continue;
            }
            let (a, b) = (node(&c, i), node(&c, r));
            let Some(dir) = (b - a).try_normalize() else { continue };
            let mid = (a + b) * 0.5;
            let hw = Continent::river_width(c.discharge[i]) * OLD_VOXEL * 0.5;
            let level = river_level(&c, i).min(river_level(&c, r)) * OLD_VOXEL;
            let q = mid + vec2(-dir.y, dir.x) * (hw + m(5.0));
            let (fx, fz) = (q.x / cs - 0.5, q.y / cs - 0.5);
            let (wx, wz) = (q.x as f64 + ox as f64, q.y as f64 + oz as f64);
            let (natural, _) = natural_ground(&c, seed, fx, fz, wx, wz);
            if natural - level > m(4.0) {
                walls += 1;
                if walls % 25 == 0 {
                    eprintln!("wall bank {:?} rise {:.1} m {:?}", at(mid), (natural - level) / m(1.0), biome(mid).biome);
                }
            }
        }
        for x in &c.trails.crossings {
            if x.kind == crate::trails::CrossingKind::Arch {
                eprintln!("arch bridge {:?} span {} {:?}", (x.x + ox, x.z + oz), x.span, biome(vec2(x.x as f32, x.z as f32)).biome);
            }
        }
    }

    /// Prints the cover, ground and water of a grid of columns around a world position:
    /// `PROBE=seed,x,z,radius,step cargo test --release -p worldgen column_probe -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn column_probe() {
        let v: Vec<i32> = std::env::var("PROBE").expect("PROBE").split(',').map(|s| s.parse().unwrap()).collect();
        let (seed, x, z, r, step) = (v[0] as u32, v[1], v[2], v[3], v[4]);
        let w = crate::world::GameWorld::new(seed);
        for dz in (-r..=r).step_by(step as usize) {
            let line: Vec<String> = (-r..=r)
                .step_by(step as usize)
                .map(|dx| {
                    let col = w.column(x + dx, z + dz);
                    let c = format!("{:?}", col.cover);
                    let b = format!("{:?}", col.biome);
                    format!("{}{}{:>3}{}", &c[..2], &b[..2].to_lowercase(), col.ground.floor() as i32, if col.water_surface().is_some() { '~' } else { ' ' })
                })
                .collect();
            eprintln!("{:>6} {}", z + dz, line.join(""));
        }
    }

    /// Round river mouths, where low flats lie on both sides of the grid's coastline, the
    /// edge between sand and grass ignores the simulation grid: no more of it lies along
    /// the borders of the grid's cells, or the lines between their centres, than chance
    /// puts there. Nor is it a broad band of speckle: few columns are sand alone among
    /// grass or grass alone among sand (#99).
    #[test]
    fn mouth_flats_ignore_the_grid() {
        let seed = 1;
        let c = generate(cell_desc(seed, 0, 0), SimConfig { size: 1024 });
        let cs = c.cell_size();
        let deltas: Vec<coast::Delta> = (0..c.size * c.size).filter_map(|i| coast::Delta::at(&c, seed, i)).collect();
        assert!(deltas.len() >= 20, "{} deltas", deltas.len());
        // Whether a line of the grid, or of the lattice of the noise that patches the
        // ground, runs between neighbouring columns `a` and `a + 1`.
        let line = |a: i32| {
            let cell = |v: i32, off: f32| ((v as f32 + 0.5) / cs - off).floor();
            cell(a, 0.0) != cell(a + 1, 0.0) || cell(a, 0.5) != cell(a + 1, 0.5) || (a + 1) % (PATCH as i32) == 0
        };
        // Whether a dry column shows sand (true) or grass, if it is either.
        let sandy = |col: &Column, x: i32, z: i32| match col.cover {
            _ if col.water_surface().is_some() => None,
            Cover::Beach | Cover::Dune => Some(true),
            Cover::Bank => Some(col.biome == Biome::Ocean || flat_is_sand(col.ground, ground_patch(seed, x as f64, z as f64))),
            Cover::Land => Some(col.biome == Biome::Ocean),
            _ => None,
        };
        let (mut edges, mut on_line, mut dry, mut specks) = (0, 0, 0, 0);
        for d in deltas.iter().step_by(deltas.len() / 20) {
            let span = 224;
            let (x0, z0) = (d.pos.x as i32 - span / 2, d.pos.y as i32 - span / 2);
            let s = Sampler::new(&c, seed, x0, z0, span);
            let cols: Vec<Option<bool>> = (0..span * span).map(|k| (x0 + k % span, z0 + k / span)).map(|(x, z)| sandy(&s.column(x, z), x, z)).collect();
            let at = |dx: i32, dz: i32| cols[(dz * span + dx) as usize];
            for dz in 1..span - 1 {
                for dx in 1..span - 1 {
                    let Some(here) = at(dx, dz) else { continue };
                    dry += 1;
                    if at(dx + 1, dz) == Some(!here) {
                        edges += 1;
                        on_line += line(x0 + dx) as i32;
                    }
                    if at(dx, dz + 1) == Some(!here) {
                        edges += 1;
                        on_line += line(z0 + dz) as i32;
                    }
                    if [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|&(ex, ez)| at(dx + ex, dz + ez) == Some(!here)) {
                        specks += 1;
                    }
                }
            }
        }
        eprintln!("{on_line}/{edges} sand edges on grid lines; {specks} lone columns among {dry} dry ones");
        assert!(edges > 2000, "{edges} sand edges");
        // Chance puts 2 in every cell's width of them on a line, and 1 in every 18: 8%.
        assert!(on_line * 100 < edges * 11, "{on_line}/{edges} sand edges on grid lines");
        assert!(specks * 400 < dry, "{specks} lone columns among {dry} dry ones");
    }

    /// The beach's inland edge follows the shore, not the simulation grid: few of the
    /// places where sand gives way to land lie on the line where the columns stop
    /// counting as coastal (#96).
    #[test]
    fn beach_edge_ignores_the_grid() {
        let c = generate(cell_desc(7, 0, 0), SimConfig { size: 1024 });
        let n = c.size;
        let cs = c.cell_size();
        let near_sea = |lx: i32, lz: i32| {
            let max = (n - 1) as f32;
            let (fx, fz) = (((lx as f32 + 0.5) / cs - 0.5).clamp(0.0, max), ((lz as f32 + 0.5) / cs - 0.5).clamp(0.0, max));
            let (x0, z0) = ((fx as usize).min(n - 2), (fz as usize).min(n - 2));
            [(0, 0), (1, 0), (0, 1), (1, 1)].iter().any(|&(dx, dz)| c.ocean[(z0 + dz) * n + x0 + dx])
        };
        // Low, gentle coast cells beside the sea.
        let mut spots = Vec::new();
        for i in 0..n * n {
            let (x, z) = (i % n, i / n);
            if c.ocean[i] || x < 4 || z < 4 || x >= n - 4 || z >= n - 4 || c.height[i] * OLD_VOXEL > m(3.0) || c.lake[i] != NO_LAKE {
                continue;
            }
            if [i - 1, i + 1, i - n, i + n].iter().any(|&j| c.ocean[j]) {
                spots.push(((x as f32 + 0.5) * cs, (z as f32 + 0.5) * cs));
            }
        }
        assert!(spots.len() > 50, "{} low coast cells", spots.len());
        let (mut edges, mut on_gate, mut worst, mut at) = (0, 0, 0, (0, 0));
        for &(sx, sz) in spots.iter().step_by((spots.len() / 60).max(1)) {
            let (x0, z0, span) = (sx as i32 - 96, sz as i32 - 96, 192);
            let s = Sampler::new(&c, 7, x0, z0, span);
            let cols: Vec<Column> = (0..span * span).map(|k| s.column(x0 + k % span, z0 + k / span)).collect();
            let mut here = 0;
            for dz in 0..span - 1 {
                for dx in 0..span - 1 {
                    let a = &cols[(dz * span + dx) as usize];
                    for (ex, ez) in [(1, 0), (0, 1)] {
                        let b = &cols[((dz + ez) * span + dx + ex) as usize];
                        let (beach, land) = match (a.cover, b.cover) {
                            (Cover::Beach, Cover::Land) => ((dx, dz), (dx + ex, dz + ez)),
                            (Cover::Land, Cover::Beach) => ((dx + ex, dz + ez), (dx, dz)),
                            _ => continue,
                        };
                        edges += 1;
                        if near_sea(x0 + beach.0, z0 + beach.1) != near_sea(x0 + land.0, z0 + land.1) {
                            on_gate += 1;
                            here += 1;
                        }
                    }
                }
            }
            if here > worst {
                worst = here;
                at = (sx as i32, sz as i32);
            }
        }
        eprintln!("{on_gate}/{edges} beach edges on the coastal line; worst {worst} near {},{}", at.0, at.1);
        assert!(edges > 200, "{edges} beach edges");
        assert!(on_gate * 20 < edges, "{on_gate}/{edges} beach edges on the coastal line");
    }

    /// Prints column cost on steep, flat and gorge ground:
    /// `cargo test --release -p worldgen column_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn column_cost() {
        let c = generate(cell_desc(7, 0, 0), SimConfig { size: 1024 });
        for (name, (cx, cz)) in [("mountain", (22016, 40064)), ("lowland", (30000, 15000)), ("coast gorge", (26240, 45824))] {
            let (mut best, mut sum) = (f64::MAX, 0.0);
            for _ in 0..3 {
                let t0 = std::time::Instant::now();
                let s = Sampler::new(&c, 7, cx - 256, cz - 256, 512);
                for dz in 0..512 {
                    for dx in 0..512 {
                        sum += s.column(cx - 256 + dx, cz - 256 + dz).ground;
                    }
                }
                best = best.min(t0.elapsed().as_nanos() as f64 / 262144.0);
            }
            eprintln!("{name}: {best:.0} ns/column ({sum})");
        }
    }
}
