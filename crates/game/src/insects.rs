//! The bees and wasps about their nests (worldgen's `features::nests`).
//!
//! Each colony's bees come and go at its door all day, flying out to the flowers in
//! bloom near it, working one a while and flying home. A bee's day is worked out from the
//! clock and a hash of who it is, not kept from frame to frame: so the bees out when the
//! player comes in sight of a hive are already out about the flowers, the rest at home,
//! and they leave and come back one by one, each at its own pace and on its own errand.
//! The ways to the flowers are found when the flowers about a nest are looked over, off
//! the main thread (see [`colony`]): out from the door, up over whatever stands between,
//! and down to the bloom, never through a wall, a roof or a hedge.
//!
//! A few wasps hang about their globe and now and then dart off a little way and back.
//! Only near the player, by day, in the months they are out: there are never more than a
//! few dozen, so they cost nothing to speak of.

use std::collections::HashSet;

use glam::{DVec3, IVec3, Vec3};
use worldgen::{
    features::nests::{Nest, NestKind},
    noise::{self, hash2, hash3},
    scale::{VOXELS_PER_METRE, m64},
};

use crate::particles::ParticleInstance;

/// How near a nest must be, in metres, for its insects to be about: a bee is a speck
/// further off than this.
pub const NEST_SIGHT: f64 = 32.0;
/// How far from its nest a bee goes to a flower, in metres.
pub const FORAGE: f64 = 18.0;
/// The bees working from a colony, about half of them out at any moment; and the wasps
/// about a nest.
const BEES: usize = 12;
const WASPS: usize = 5;
/// The flowers a colony's bees are given ways to, at most, and how many are tried.
const ROUTES: usize = 14;
const TRIED: usize = 48;
/// How far a bee's way keeps from anything it could fly into, in voxels, at the least:
/// more than it wanders from it.
const CLEAR: f64 = 0.4;
/// How far a bee wanders from its way as it flies, in voxels.
const WANDER: f64 = 0.28;
/// The highest a bee climbs over what is in its way, above the higher of its door and
/// its flower, in voxels.
const CLIMB: i32 = 14;

/// A way from a colony's door to a flower, clear of everything solid: a line of points in
/// world voxels, the door's mouth first and the flower last.
#[derive(Clone, Debug)]
pub struct Route {
    points: Vec<DVec3>,
    /// How far along the way each point is.
    along: Vec<f64>,
}

impl Route {
    fn new(points: Vec<DVec3>) -> Route {
        let mut along = vec![0.0];
        for w in points.windows(2) {
            along.push(along[along.len() - 1] + w[0].distance(w[1]));
        }
        Route { points, along }
    }

    pub fn length(&self) -> f64 {
        self.along[self.along.len() - 1]
    }

    /// Where the flower is worked from.
    pub fn flower(&self) -> DVec3 {
        self.points[self.points.len() - 1]
    }

    /// The point `d` voxels along the way.
    fn at(&self, d: f64) -> DVec3 {
        let d = d.clamp(0.0, self.length());
        let k = self.along.partition_point(|&a| a <= d).clamp(1, self.points.len() - 1);
        let (a, b) = (self.along[k - 1], self.along[k]);
        let t = if b > a { (d - a) / (b - a) } else { 1.0 };
        self.points[k - 1].lerp(self.points[k], t)
    }
}

/// A colony of bees and the ways its bees fly to the flowers about it.
#[derive(Clone, Debug)]
pub struct Colony {
    pub nest: Nest,
    pub routes: Vec<Route>,
}

/// The ways from bees' nest `nest` to the flowers standing in `flowers` (each the world
/// voxel its flower stands in), as far as `blocked` says what a bee cannot fly through
/// (anything solid, leafy or wet). A flower is only flown to where it stands in the open
/// on ground: not one the world names under a trough or a wall. Where there are none, the
/// bees make short flights out about the door and back. The same flowers give the same
/// ways each time, so a bee's errands do not change as they are looked over again.
pub fn colony(nest: Nest, flowers: &[IVec3], blocked: &mut impl FnMut(IVec3) -> bool) -> Colony {
    let vpm = VOXELS_PER_METRE as f64;
    let mouth = nest.mouth();
    let mut memo = Memo::default();
    let mut list: Vec<IVec3> = flowers
        .iter()
        .copied()
        .filter(|f| {
            let (dx, dz) = (f.x as f64 + 0.5 - mouth.x, f.z as f64 + 0.5 - mouth.z);
            dx.hypot(dz) < FORAGE * vpm && (f.y as f64 - mouth.y).abs() < 8.0 * vpm
        })
        .collect();
    // In an order of their own, not nearest first, so a colony works flowers all about it.
    list.sort_by_key(|f| (hash3(0xf10e, f.x, f.y, f.z), f.x, f.y, f.z));
    list.dedup();
    let mut routes = Vec::new();
    for f in list.into_iter().take(TRIED) {
        if routes.len() == ROUTES {
            break;
        }
        // Standing in the open, on the ground the chunk has there.
        if memo.blocked(f, blocked) || memo.blocked(f + IVec3::Y, blocked) || !memo.blocked(f - IVec3::Y, blocked) {
            continue;
        }
        // Just over the bloom, which stands in the voxel above the ground.
        let over = f.as_dvec3() + DVec3::new(0.5, 0.8, 0.5);
        routes.extend(route(&nest, over, blocked, &mut memo));
    }
    if routes.len() < 3 {
        // Nothing in bloom near: flights out a little way, to come back.
        for k in 0..8 {
            let h = hash3(0x0b17, nest.door.x, nest.door.y + k, nest.door.z);
            let a = noise::unit(h) as f64 * std::f64::consts::TAU;
            let r = (3.0 + 4.0 * noise::unit(h >> 3) as f64) * vpm;
            let to = mouth + DVec3::new(a.cos() * r, (noise::unit(h >> 5) as f64 - 0.3) * vpm, a.sin() * r);
            if !memo.near(to, blocked) {
                routes.extend(route(&nest, to, blocked, &mut memo));
            }
        }
    }
    Colony { nest, routes }
}

/// What has been asked of `blocked` already, as a way is looked for.
#[derive(Default)]
struct Memo {
    known: HashSet<IVec3>,
    shut: HashSet<IVec3>,
}

impl Memo {
    fn blocked(&mut self, q: IVec3, blocked: &mut impl FnMut(IVec3) -> bool) -> bool {
        if self.shut.contains(&q) {
            return true;
        }
        if self.known.contains(&q) {
            return false;
        }
        let b = blocked(q);
        if b {
            self.shut.insert(q);
        } else {
            self.known.insert(q);
        }
        b
    }

    /// Whether anything is within [`CLEAR`] of `p`.
    fn near(&mut self, p: DVec3, blocked: &mut impl FnMut(IVec3) -> bool) -> bool {
        for k in 0..8 {
            let o = DVec3::new(if k & 1 == 0 { -CLEAR } else { CLEAR }, if k & 2 == 0 { -CLEAR } else { CLEAR }, if k & 4 == 0 { -CLEAR } else { CLEAR });
            if self.blocked((p + o).floor().as_ivec3(), blocked) {
                return true;
            }
        }
        false
    }

    /// Whether the way through `points` keeps [`CLEAR`] of everything all along.
    fn clear(&mut self, points: &[DVec3], blocked: &mut impl FnMut(IVec3) -> bool) -> bool {
        for w in points.windows(2) {
            let n = (w[0].distance(w[1]) / 0.2).ceil().max(1.0) as usize;
            for i in 0..=n {
                if self.near(w[0].lerp(w[1], i as f64 / n as f64), blocked) {
                    return false;
                }
            }
        }
        true
    }
}

/// A way from `nest`'s door to `to`: straight out from the door, up to a height clear of
/// everything between, across and down to it; the lowest such that is clear all along.
fn route(nest: &Nest, to: DVec3, blocked: &mut impl FnMut(IVec3) -> bool, memo: &mut Memo) -> Option<Route> {
    let mouth = nest.mouth();
    let out = mouth + nest.out.as_dvec3() * 1.2;
    if !memo.clear(&[mouth, out], blocked) {
        return None;
    }
    let base = out.y.max(to.y);
    let flat = |p: DVec3, y: f64| DVec3::new(p.x, y, p.z);
    for rise in 0..=CLIMB {
        let y = base + 0.6 + rise as f64;
        // A gentle climb and fall where there is room, or straight up and down.
        let gentle = [mouth, out, flat(out.lerp(to, 0.2), y), flat(out.lerp(to, 0.8), y), to];
        if memo.clear(&gentle, blocked) {
            return Some(Route::new(gentle.to_vec()));
        }
        let steep = [mouth, out, flat(out, y), flat(to, y), to];
        if memo.clear(&steep, blocked) {
            return Some(Route::new(steep.to_vec()));
        }
    }
    None
}

/// Where the `k`th bee of colony `c` is at `t` seconds on the clock, if it is out, and
/// where it was a moment before (for the way it faces).
fn bee(c: &Colony, k: usize, t: f64) -> Option<DVec3> {
    if c.routes.is_empty() {
        return None;
    }
    let unit = |h: u32, n: i32| noise::unit(hash2(h, n, 0x5eed)) as f64;
    let d = c.nest.door;
    let h = hash3(0xbee5, d.x, d.y.wrapping_mul(64) + k as i32, d.z);
    // Its errands, one after another, each in a round of the bee's own length.
    let round = 26.0 + 24.0 * unit(h, 1);
    let tt = t + unit(h, 2) * round;
    let n = (tt / round).floor();
    let s = tt - n * round;
    let e = hash2(h, n as i32, 0x0e44);
    let r = &c.routes[(e % c.routes.len() as u32) as usize];
    let len = r.length();
    let speed = m64(1.9 + 1.4 * unit(h, 3)) * (0.85 + 0.3 * unit(e, 1));
    let fly = len / speed;
    // A while at home between errands, and a while at the flower, as long as the round
    // leaves room for.
    const HOME: f64 = 4.0;
    let mut work = 2.0 + 6.0 * unit(e, 2);
    if 2.0 * fly + work > round - HOME {
        work = round - HOME - 2.0 * fly;
    }
    if work < 1.0 {
        return None;
    }
    let trip = 2.0 * fly + work;
    let s = s - (HOME * 0.5 + unit(e, 3) * (round - HOME - trip));
    if !(0.0..trip).contains(&s) {
        return None;
    }
    // Picking up speed from the door and slowing as it comes in, never quite stopping.
    let ease = |u: f64| 0.4 * u + 0.6 * u * u * (3.0 - 2.0 * u);
    let seed = (h % 10_000) as f64;
    let wander = |a: f64, how: f64| {
        DVec3::new(
            noise::perlin2(0x1b, a * 1.9 + seed, 0.0) as f64,
            noise::perlin2(0x2b, a * 1.9 + seed, 4.0) as f64 * 0.6,
            noise::perlin2(0x3b, a * 1.9 + seed, 8.0) as f64,
        ) * how
    };
    let along = |d: f64| {
        // Wandering most in the open, not at all where it leaves and comes in.
        let ends = (d.min(len - d) / 1.5).clamp(0.0, 1.0);
        r.at(d) + wander(t, WANDER * ends)
    };
    Some(if s < fly {
        along(ease(s / fly) * len)
    } else if s < fly + work {
        // Working the flower: hanging over it with small darts about it, now and then
        // settling on it a moment.
        let q = s - fly;
        let settle = (noise::perlin2(0x4b, q * 0.7 + seed, 2.0) as f64).max(0.0);
        r.flower() + wander(t * 1.6, WANDER * 0.8) * (1.0 - settle) - DVec3::Y * 0.2 * settle
    } else {
        along(len - ease((s - fly - work) / fly) * len)
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Doing {
    /// Making for `to`.
    Flying,
    /// Hanging about, for `timer` seconds more.
    Hovering,
}

/// A wasp about its nest.
struct Wasp {
    /// The nest it belongs to, by its door.
    nest: IVec3,
    pos: DVec3,
    vel: Vec3,
    to: DVec3,
    /// Whether `to` is home.
    homing: bool,
    doing: Doing,
    timer: f32,
    seed: f32,
    yaw: f32,
}

/// A bee out this moment: where, and the way it faces.
struct Out {
    pos: DVec3,
    yaw: f32,
    seed: f32,
}

/// Every bee and wasp in the air.
pub struct Insects {
    wasps: Vec<Wasp>,
    bees: Vec<Out>,
    rng: u32,
    /// Added to the clock the bees keep, so that a screenshot can be taken at another
    /// moment of their day (`VOXEL_CLOCK`).
    pub clock: f64,
}

/// Whether bees (or wasps) fly on date `date` (0 at the spring equinox): from the first
/// warm days of spring to the middle of autumn, wasps starting later and lasting a
/// little longer into the autumn than the bees.
pub fn on_the_wing(kind: NestKind, date: f32) -> bool {
    match kind {
        NestKind::Bees => date > 0.02 && date < 0.6,
        NestKind::Wasps => date > 0.1 && date < 0.63,
    }
}

impl Insects {
    pub fn new() -> Self {
        Self { wasps: Vec::new(), bees: Vec::new(), rng: 0x6a09_e667, clock: 0.0 }
    }

    fn unit(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        noise::unit(self.rng)
    }

    /// Moves them on by `dt`, to `time` on the clock. `flying` is whether the weather and
    /// the light let them out at all; `nests` are the nests about the player, the wasps'
    /// among them, and `colonies` the bees' with their ways to the flowers.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, dt: f32, camera: DVec3, nests: &[Nest], colonies: &[Colony], date: f32, flying: bool, time: f64) {
        let vpm = VOXELS_PER_METRE as f64;
        let near = |n: &Nest| (n.mouth() - camera).length() < NEST_SIGHT * vpm;
        // The bees out now, wherever their errands have them.
        self.bees.clear();
        if flying && on_the_wing(NestKind::Bees, date) {
            let t = time + self.clock;
            for c in colonies.iter().filter(|c| near(&c.nest)) {
                for k in 0..BEES {
                    let Some(pos) = bee(c, k, t) else { continue };
                    let before = bee(c, k, t - 0.08).unwrap_or(pos);
                    let go = pos - before;
                    let yaw = if go.x.hypot(go.z) > 1e-3 { (-go.x as f32).atan2(go.z as f32) } else { (hash2(k as u32, c.nest.door.x, c.nest.door.z) % 628) as f32 * 0.01 };
                    self.bees.push(Out { pos, yaw, seed: k as f32 * 37.0 });
                }
            }
        }
        // Those whose nest is out of sight go, and all of them when the day or the year
        // closes; one gone home in the dark is not seen to go, being out of sight.
        self.wasps.retain(|i| flying && on_the_wing(NestKind::Wasps, date) && nests.iter().any(|n| n.door == i.nest && near(n)));
        if flying {
            for n in nests.iter().filter(|n| n.kind == NestKind::Wasps && near(n) && on_the_wing(n.kind, date)) {
                let have = self.wasps.iter().filter(|i| i.nest == n.door).count();
                // One at a time, from the door: they come out, not appear in the air.
                if have < WASPS && self.unit() < dt * 2.0 {
                    let seed = self.unit() * 1000.0;
                    let home = n.mouth();
                    self.wasps.push(Wasp { nest: n.door, pos: home, vel: Vec3::ZERO, to: home, homing: true, doing: Doing::Hovering, timer: 0.3, seed, yaw: 0.0 });
                }
            }
        }
        for k in 0..self.wasps.len() {
            let Some(nest) = nests.iter().find(|n| n.door == self.wasps[k].nest).copied() else { continue };
            let home = nest.mouth();
            if self.wasps[k].doing == Doing::Hovering {
                self.wasps[k].timer -= dt;
                if self.wasps[k].timer <= 0.0 {
                    // Done here: off a short way, or home again.
                    let (homing, to) = if self.wasps[k].homing { (false, self.away(&nest)) } else { (true, home) };
                    let i = &mut self.wasps[k];
                    i.homing = homing;
                    i.to = to;
                    i.doing = Doing::Flying;
                }
            }
            let roll = self.unit();
            let i = &mut self.wasps[k];
            let (speed, wobble): (f32, f32) = (2.4, 1.4);
            let a = time + i.seed as f64;
            let jitter = Vec3::new(
                noise::perlin2(0x1b, a * 2.3, 0.0),
                noise::perlin2(0x2b, a * 2.3, 4.0) * 0.6,
                noise::perlin2(0x3b, a * 2.3, 8.0),
            ) * wobble;
            let off = (i.to - i.pos).as_vec3() / VOXELS_PER_METRE;
            let want = match i.doing {
                // Slowing as it comes in, so it does not overshoot the door.
                Doing::Flying => off.normalize_or_zero() * speed.min(off.length() * 2.5 + 0.4) + jitter,
                // Holding over the spot with small darts about it.
                Doing::Hovering => off * 3.0 + jitter * 0.8,
            };
            i.vel += (want - i.vel) * (1.0 - (-6.0 * dt).exp());
            i.pos += (i.vel * VOXELS_PER_METRE * dt).as_dvec3();
            if i.doing == Doing::Flying && off.length() < 0.25 {
                i.doing = Doing::Hovering;
                i.timer = if i.homing { 0.5 + roll * 2.0 } else { 1.5 + roll * 3.5 };
            }
            if i.vel.x.hypot(i.vel.z) > 0.1 {
                i.yaw = (-i.vel.x).atan2(i.vel.z);
            }
        }
    }

    /// Where a wasp leaving `nest` goes: a short way off, to come back.
    fn away(&mut self, nest: &Nest) -> DVec3 {
        let vpm = VOXELS_PER_METRE as f64;
        let reach = self.unit() as f64 * 3.0 + 0.8;
        let a = self.unit() as f64 * std::f64::consts::TAU;
        let drop = (self.unit() as f64 - 0.5) * 1.2;
        nest.mouth() + DVec3::new(a.cos() * reach, drop, a.sin() * reach) * vpm
    }

    /// A body and a blur of wings for each, camera-relative.
    pub fn draw(&self, camera: DVec3, time: f64, out: &mut Vec<ParticleInstance>) {
        let bees = self.bees.iter().map(|b| (NestKind::Bees, b.pos, b.yaw, b.seed));
        let wasps = self.wasps.iter().map(|w| (NestKind::Wasps, w.pos, w.yaw, w.seed));
        let vpm = VOXELS_PER_METRE;
        for (kind, pos, yaw, seed) in bees.chain(wasps) {
            let rel = (pos - camera).as_vec3();
            // A little bigger than life further off, or a bee is lost a few steps away.
            let grow = (rel.length() / vpm / 3.0).clamp(1.4, 3.0);
            let (body, colour) = match kind {
                NestKind::Bees => ([0.045, 0.04, 0.075], [0.34, 0.2, 0.05]),
                NestKind::Wasps => ([0.04, 0.04, 0.085], [0.72, 0.56, 0.06]),
            };
            out.push(ParticleInstance {
                pos: rel.to_array(),
                yaw,
                size: body.map(|s| s * vpm * grow),
                glow: 0.0,
                color: [colour[0], colour[1], colour[2], 1.0],
                tilt: [0.0, 0.0],
                dissolve: 0.0,
            });
            // The wings beat too fast to see: a pale blur over the back, shimmering.
            let shimmer = 0.25 + 0.15 * ((time * 60.0 + seed as f64).sin() as f32);
            out.push(ParticleInstance {
                pos: (rel + Vec3::Y * 0.03 * vpm * grow).to_array(),
                yaw,
                size: [0.11 * vpm * grow, 0.005 * vpm * grow, 0.05 * vpm * grow],
                glow: 0.0,
                color: [0.85, 0.88, 0.9, shimmer],
                tilt: [0.0, 0.0],
                dissolve: 0.0,
            });
        }
    }

    /// How many bees are out this moment.
    pub fn bees_out(&self) -> usize {
        self.bees.len()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.wasps.len() + self.bees.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldgen::features::nests::Host;

    fn nest(kind: NestKind) -> Nest {
        let (host, out) = if kind == NestKind::Bees { (Host::Hollow, IVec3::X) } else { (Host::Branch, IVec3::NEG_Y) };
        Nest { kind, host, door: IVec3::new(10, 20, 10), out, host_at: IVec3::new(8, 15, 10) }
    }

    /// Ground at y 14 and below; the nest's tree a trunk at x 8..10; a house between the
    /// nest and the flowers, its walls from x 20 to 27 and its roof over-hanging them;
    /// and a trough out by the flowers.
    fn solid(q: IVec3) -> bool {
        let trunk = (8..10).contains(&q.x) && (9..12).contains(&q.z) && q.y < 30;
        let house = (20..28).contains(&q.x) && (0..30).contains(&q.z) && q.y < 22;
        let roof = (18..30).contains(&q.x) && (-2..32).contains(&q.z) && (22..25).contains(&q.y);
        let trough = (40..43).contains(&q.x) && (10..12).contains(&q.z) && q.y == 15;
        q.y <= 14 || trunk || house || roof || trough
    }

    fn flowers() -> Vec<IVec3> {
        let mut out = Vec::new();
        for x in (32..50).step_by(3) {
            for z in (0..24).step_by(4) {
                out.push(IVec3::new(x, 15, z));
            }
        }
        // And one the world names under the trough.
        out.push(IVec3::new(41, 15, 11));
        out
    }

    #[test]
    fn bees_fly_round_what_stands_in_their_way_and_never_into_it() {
        let c = colony(nest(NestKind::Bees), &flowers(), &mut |q| solid(q));
        assert!(c.routes.len() >= 8, "only {} ways found", c.routes.len());
        // None to the flower under the trough.
        assert!(c.routes.iter().all(|r| r.flower().floor().as_ivec3() != IVec3::new(41, 15, 11)));
        let (mut out, mut over_the_house) = (0, 0);
        for step in 0..40_000 {
            let t = step as f64 * 0.05;
            for k in 0..BEES {
                let Some(p) = bee(&c, k, t) else { continue };
                out += 1;
                assert!(!solid(p.floor().as_ivec3()), "bee {k} inside something at {p:?}, {t} s");
                if (20.0..28.0).contains(&p.x) {
                    over_the_house += 1;
                    assert!(p.y > 25.0, "bee {k} under the roof at {p:?}");
                }
            }
        }
        assert!(out > 0 && over_the_house > 0, "{out} out, {over_the_house} over the house");
    }

    #[test]
    fn the_bees_out_are_the_same_whether_the_player_has_just_come_or_has_stood_there() {
        let c = colony(nest(NestKind::Bees), &flowers(), &mut |q| solid(q));
        let n = nest(NestKind::Bees);
        let cam = DVec3::new(20.0, 18.0, 20.0);
        let colonies = [c];
        // One who has stood by the nest a minute, and one who has just come.
        let mut stayed = Insects::new();
        for step in 0..3600 {
            stayed.update(1.0 / 60.0, cam, &[n], &colonies, 0.3, true, 600.0 + step as f64 / 60.0);
        }
        let mut come = Insects::new();
        come.update(1.0 / 60.0, cam, &[n], &colonies, 0.3, true, 600.0 + 3599.0 / 60.0);
        assert_eq!(stayed.bees_out(), come.bees_out());
        for (a, b) in stayed.bees.iter().zip(&come.bees) {
            assert_eq!(a.pos, b.pos);
        }
        // Never all out, nor all at home, and never many leaving at once.
        let mut last = None;
        for step in 0..6000 {
            come.update(0.1, cam, &[n], &colonies, 0.3, true, step as f64 * 0.1);
            let now = come.bees_out();
            assert!(now < BEES, "all {now} out at once at {} s", step as f64 * 0.1);
            if let Some(last) = last {
                assert!(now.abs_diff(last) <= 2, "{last} to {now} out in a tenth of a second");
            }
            last = Some(now);
        }
        // None out in the winter, nor when it is too dark or wet to fly.
        come.update(1.0 / 60.0, cam, &[n], &colonies, 0.8, true, 100.0);
        assert_eq!(come.bees_out(), 0);
        come.update(1.0 / 60.0, cam, &[n], &colonies, 0.3, false, 100.0);
        assert_eq!(come.bees_out(), 0);
    }

    #[test]
    fn each_bee_keeps_its_own_time() {
        let c = colony(nest(NestKind::Bees), &flowers(), &mut |q| solid(q));
        // Over a while, the bees leave home at all sorts of moments, not together.
        let mut left = Vec::new();
        for k in 0..BEES {
            let mut was = bee(&c, k, 0.0).is_some();
            for step in 1..2400 {
                let t = step as f64 * 0.05;
                let is = bee(&c, k, t).is_some();
                if is && !was {
                    left.push((t * 2.0).round() as i64);
                }
                was = is;
            }
        }
        left.sort();
        let apart = left.len();
        left.dedup();
        assert!(apart >= BEES && left.len() * 10 >= apart * 8, "{apart} errands begun at only {} moments", left.len());
    }

    #[test]
    fn wasps_keep_about_their_nest_and_go_when_it_is_left_behind() {
        let n = nest(NestKind::Wasps);
        let mut wasps = Insects::new();
        for step in 0..3000 {
            wasps.update(1.0 / 60.0, DVec3::new(20.0, 18.0, 20.0), &[n], &[], 0.4, true, step as f64 / 60.0);
            for w in &wasps.wasps {
                assert!((w.pos - n.mouth()).length() < 6.0 * VOXELS_PER_METRE as f64);
            }
        }
        assert!(wasps.len() >= 3);
        let mut out = Vec::new();
        wasps.draw(DVec3::ZERO, 1.0, &mut out);
        assert_eq!(out.len(), wasps.len() * 2);
        // Walked away from, they are gone.
        wasps.update(1.0 / 60.0, DVec3::new(2000.0, 18.0, 20.0), &[n], &[], 0.4, true, 60.0);
        assert_eq!(wasps.len(), 0);
    }
}
