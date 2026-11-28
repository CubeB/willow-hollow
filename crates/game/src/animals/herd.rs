//! A herd and the beasts in it: grazing, wandering, drifting slowly as a group, and
//! backing away from the player.
//!
//! Each beast goes its own way within reach of the herd's middle, which drifts slowly
//! over the herd's range, or mills about inside its pen. Every step is checked against
//! the ground read from the voxels (`ground.rs`): no beast walks into water deeper than
//! it wades, up a step higher than it climbs, or under anything lower than itself. The
//! wild keep their distance: within a kind's flight distance of the player the herd
//! turns and goes, the nearest at a run, and stops to look back once clear; after a
//! while with no one near they settle to grazing again. Nothing here ever comes at the
//! player. The kept only step out of the way.

use std::{collections::HashSet, sync::Arc};

use glam::{DVec2, DVec3};
use worldgen::{
    fauna::{Habits, Kind, RANGE, Site},
    noise::{hash2, unit},
    scale::{VOXELS_PER_METRE, m64},
};

use super::{
    ground::{Cell, Ground, ROOM},
    model::{self, Gait, Look, Pose, Role, Shape},
};

/// A pen, a coop's yard or a pasture: the fence line round it, and its gate.
#[derive(Clone, Debug, PartialEq)]
pub struct Pen {
    /// The fence, world voxel columns (x, z), corner to corner round it; the last
    /// corner joins the first.
    pub fence: Vec<DVec2>,
    /// Where the gate is: the side of the fence it is in (from corner k to the next) and
    /// how far along it, 0 to 1. It is shut: until someone drives the animals out
    /// through it, they treat it as fence.
    pub gate: Option<(usize, f64)>,
}

impl Pen {
    /// A rectangular pen about `middle`, `half` voxels from the middle to each side,
    /// turned `turn` radians, the gate in the middle of the side facing `gate_toward`
    /// (if given).
    pub fn rect(middle: DVec2, half: DVec2, turn: f64, gate_toward: Option<DVec2>) -> Pen {
        let (s, c) = turn.sin_cos();
        let corner = |x: f64, z: f64| middle + DVec2::new(x * c - z * s, x * s + z * c);
        let fence = vec![corner(-half.x, -half.y), corner(half.x, -half.y), corner(half.x, half.y), corner(-half.x, half.y)];
        let mut pen = Pen { fence, gate: None };
        if let Some(to) = gate_toward {
            let side = (0..4).min_by(|&a, &b| pen.side_middle(a).distance(to).total_cmp(&pen.side_middle(b).distance(to)));
            pen.gate = side.map(|k| (k, 0.5));
        }
        pen
    }

    fn side(&self, k: usize) -> (DVec2, DVec2) {
        (self.fence[k], self.fence[(k + 1) % self.fence.len()])
    }

    fn side_middle(&self, k: usize) -> DVec2 {
        let (a, b) = self.side(k);
        (a + b) * 0.5
    }

    /// Where the gate is.
    pub fn gate_at(&self) -> Option<DVec2> {
        self.gate.filter(|g| g.0 < self.fence.len()).map(|(k, t)| {
            let (a, b) = self.side(k);
            a + (b - a) * t
        })
    }

    /// Whether `p` is inside the fence.
    pub fn inside(&self, p: DVec2) -> bool {
        let n = self.fence.len();
        let mut inside = false;
        for k in 0..n {
            let (a, b) = self.side(k);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                inside = !inside;
            }
        }
        inside
    }

    /// How far `p` is from the nearest stretch of fence.
    pub fn clearance(&self, p: DVec2) -> f64 {
        (0..self.fence.len())
            .map(|k| {
                let (a, b) = self.side(k);
                let ab = b - a;
                let t = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
                p.distance(a + ab * t)
            })
            .fold(f64::MAX, f64::min)
    }

    /// Inside, with at least `margin` to spare from the fence.
    pub fn holds(&self, p: DVec2, margin: f64) -> bool {
        self.inside(p) && self.clearance(p) >= margin
    }

    pub fn bounds(&self) -> (DVec2, DVec2) {
        let lo = self.fence.iter().fold(DVec2::MAX, |a, &b| a.min(b));
        let hi = self.fence.iter().fold(DVec2::MIN, |a, &b| a.max(b));
        (lo, hi)
    }

    pub fn middle(&self) -> DVec2 {
        self.fence.iter().fold(DVec2::ZERO, |a, &b| a + b) / self.fence.len().max(1) as f64
    }

    /// The pen's area, in square metres.
    pub fn area(&self) -> f64 {
        let n = self.fence.len();
        let twice: f64 = (0..n).map(|k| self.fence[k].perp_dot(self.fence[(k + 1) % n])).sum();
        twice.abs() * 0.5 / (VOXELS_PER_METRE as f64).powi(2)
    }
}

/// Where a herd may go.
#[derive(Clone, Debug, PartialEq)]
pub enum Fold {
    /// Anywhere within `reach` voxels of home, as far as the ground goes.
    Range { home: DVec2, reach: f64 },
    /// Inside a fence.
    Pen(Pen),
}

impl Fold {
    /// The point nearest `p` that the herd's middle may go to.
    fn keep(&self, p: DVec2, margin: f64) -> DVec2 {
        match self {
            Fold::Range { home, reach } => {
                let off = p - *home;
                if off.length() > *reach { *home + off.normalize_or_zero() * *reach } else { p }
            }
            Fold::Pen(pen) => {
                if pen.holds(p, margin) {
                    return p;
                }
                // In toward the middle until it is well inside.
                let m = pen.middle();
                (1..=10).map(|k| p + (m - p) * (k as f64 / 10.0)).find(|&q| pen.holds(q, margin)).unwrap_or(m)
            }
        }
    }

    pub fn middle(&self) -> DVec2 {
        match self {
            Fold::Range { home, .. } => *home,
            Fold::Pen(pen) => pen.middle(),
        }
    }
}

/// What a beast is about.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    /// Head down, cropping the grass.
    Graze,
    /// Standing, looking about.
    Stand,
    /// Going to a spot near the herd's middle.
    Walk,
    /// Head up, watching the player.
    Watch,
    /// Going away from the player.
    Flee,
}

/// One animal.
#[derive(Clone, Debug)]
pub struct Beast {
    pub look: Look,
    /// Where its feet are, in world voxels; the height eases to the ground under it.
    pub pos: DVec3,
    /// Which way it faces, as a camera's yaw.
    pub facing: f32,
    pub pose: Pose,
    pub act: Act,
    /// How fast it is going, metres a second.
    pub speed: f32,
    goal: Option<DVec2>,
    timer: f32,
    clock: f32,
    dice: u32,
    /// Its own pace, as a share of its kind's.
    pace: f32,
    /// How far its feet went this moment without it going anywhere, metres a second:
    /// turning on the spot, or stepping aside from another, so that it steps rather
    /// than slides.
    step: f32,
}

impl Beast {
    fn new(look: Look, pos: DVec3, facing: f32, seed: u32) -> Self {
        let mut b = Beast {
            look,
            pos,
            facing,
            pose: Pose::default(),
            act: Act::Graze,
            speed: 0.0,
            goal: None,
            timer: 0.0,
            clock: 0.0,
            dice: seed | 1,
            pace: 0.0,
            step: 0.0,
        };
        b.pace = b.range(0.85, 1.15);
        b.clock = b.range(0.0, 60.0);
        b.timer = b.range(1.0, 10.0);
        b.pose.graze = if b.unit() < 0.7 { 1.0 } else { 0.0 };
        if b.pose.graze < 0.5 {
            b.act = Act::Stand;
        }
        b
    }

    fn unit(&mut self) -> f32 {
        // A xorshift: each beast its own dice, the same each time for the same steps.
        let mut x = self.dice;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.dice = x;
        unit(x)
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    fn flat(&self) -> DVec2 {
        DVec2::new(self.pos.x, self.pos.z)
    }
}

/// How the moment looks to a herd.
pub struct Moment<'a> {
    pub ground: &'a Ground,
    /// Where the player is, if anywhere near.
    pub player: Option<DVec3>,
    /// The time of day, for the herds that are tended; none, and they are left as they
    /// are.
    pub time: Option<Time>,
}

/// The time of day as the tended herds keep it (#206).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Time {
    /// The day, as `villagers::day_number` counts them.
    pub day: i64,
    pub hour: f32,
    /// When the sun sets that day (see `villagers::day::sunset`).
    pub sunset: f32,
}

/// A herd of one kind.
pub struct Herd {
    pub kind: Kind,
    pub habits: Habits,
    pub fold: Fold,
    pub beasts: Vec<Beast>,
    /// The ground it walks on, once read.
    pub ground: Option<Arc<Ground>>,
    /// Where the herd is drifting about, and which way.
    pub focus: DVec2,
    drift: f32,
    /// Seconds since it was last frightened.
    pub calm: f32,
    /// How many to stand up, and who they are, from this.
    pub count: usize,
    pub seed: u32,
    /// The height of home, for where the first are stood.
    pub home_y: f64,
    /// Why it is here, for the log.
    pub reason: String,
    dice: u32,
    /// How its people tend it, if they do (#206), and how a driven herd is held now.
    pub tend: Option<Tend>,
    pub stage: Option<Stage>,
    /// How close about its middle it keeps, as a share of its kind's spread: bunched up
    /// as it is driven, or as hens are fed.
    tight: f64,
    /// Where the one being milked is held still, and the way it faces.
    hold: Option<(DVec2, f32)>,
}

/// Metres to voxels, for positions.
fn v64(metres: f32) -> f64 {
    m64(metres as f64)
}

impl Herd {
    fn new(kind: Kind, count: usize, fold: Fold, home_y: f64, seed: u32, reason: String) -> Herd {
        let focus = fold.middle();
        Herd {
            kind,
            habits: kind.habits(),
            fold,
            beasts: Vec::new(),
            ground: None,
            focus,
            drift: unit(hash2(seed, 9, 9)) * std::f32::consts::TAU,
            calm: 1000.0,
            count,
            seed,
            home_y,
            reason,
            dice: seed | 1,
            tend: None,
            stage: None,
            tight: 1.0,
            hold: None,
        }
    }

    /// Holds a tended herd as its day has it at `time`: in the fold or out of it, driven
    /// along between them, bunched up about the hens' feed, or one of them held still to
    /// be milked.
    pub(super) fn follow(&mut self, time: Option<Time>) {
        self.tight = 1.0;
        self.hold = None;
        let Some(Time { day, hour, sunset }) = time else { return };
        match &self.tend {
            Some(Tend::Drove(d)) => {
                let h = d.hours(day, sunset);
                let (stage, at) = d.now(&h, hour);
                let changed = self.stage != Some(stage);
                self.stage = Some(stage);
                match stage {
                    Stage::Folded if changed => {
                        self.fold = Fold::Pen(d.fold.clone());
                        self.focus = at;
                    }
                    Stage::Grazing if changed => {
                        self.fold = Fold::Pen(d.pasture.clone());
                        self.focus = at;
                    }
                    Stage::Out | Stage::Back => {
                        self.fold = Fold::Range { home: at, reach: 0.0 };
                        self.focus = at;
                        self.tight = 0.35;
                    }
                    _ => {}
                }
                if let Some((a, b)) = h.milk
                    && stage == Stage::Grazing
                    && (a..b).contains(&hour)
                {
                    let (beast, out, _, _) = d.milking();
                    self.hold = Some((beast, out.y.atan2(out.x) as f32));
                }
            }
            Some(Tend::Fed(key, at)) => {
                let (a, b) = feeding(*key, day);
                if (a..b + 0.05).contains(&hour) {
                    self.focus = *at;
                    self.tight = 0.3;
                }
            }
            None => {}
        }
    }

    /// The fold of a driven herd, if it has one.
    fn drove(&self) -> Option<&Drove> {
        match &self.tend {
            Some(Tend::Drove(d)) => Some(d),
            _ => None,
        }
    }

    /// Whether `p` is on the wrong side of a driven herd's fold for now: out of it once
    /// it is shut, in it while the herd grazes.
    fn wrong_side(&self, p: DVec2) -> bool {
        let Some(d) = self.drove() else { return false };
        match self.stage.unwrap_or(Stage::Folded) {
            Stage::Folded => !d.fold.inside(p),
            Stage::Grazing => d.fold.inside(p) || d.fold.clearance(p) < v64(0.6),
            _ => false,
        }
    }

    /// Where a beast at `from` going to `to` heads for: straight there, or by the gate
    /// of the fold when one is in it and the other not.
    fn by_gate(&self, from: DVec2, to: DVec2) -> DVec2 {
        let Some(d) = self.drove() else { return to };
        let inside = d.fold.inside(from);
        if inside == d.fold.inside(to) {
            return to;
        }
        let through = if inside { d.out } else { -d.out };
        if from.distance(d.gate) < v64(0.8) { d.gate + through * v64(1.5) } else { d.gate - through * v64(0.7) }
    }

    /// Whether a step from `from` to `to` keeps to a driven herd's fold: off its hurdles
    /// but at the gate, and in or out through the gate only while it is open.
    fn through_fold(&self, look: &Look, from: DVec2, to: DVec2) -> bool {
        let Some(d) = self.drove() else { return true };
        let at_gate = to.distance(d.gate) < v64(GATE);
        let margin = v64(look.width * 0.5 + 0.15);
        let near = d.fold.clearance(to);
        if !at_gate && near < margin && near < d.fold.clearance(from) {
            return false;
        }
        let (was, will) = (d.fold.inside(from), d.fold.inside(to));
        if was == will {
            return true;
        }
        let open = match self.stage.unwrap_or(Stage::Folded) {
            // A straggler may still come in once it is shut, and one left in still get
            // out to the grass.
            Stage::Folded => !was,
            Stage::Grazing => was,
            _ => true,
        };
        open && at_gate
    }

    /// Holds a beast still at `spot`, facing `yaw`, walking it there first.
    fn hold_still(&self, b: &mut Beast, spot: DVec2, yaw: f32, dt: f32) {
        if b.flat().distance(spot) > v64(0.3) {
            b.act = Act::Walk;
            b.goal = Some(spot);
            b.timer = 1.0;
        } else {
            let pi = std::f32::consts::PI;
            b.act = Act::Stand;
            b.goal = None;
            b.timer = 1.0;
            b.facing += ((yaw - b.facing + pi).rem_euclid(2.0 * pi) - pi) * (dt * 2.0).min(1.0);
        }
    }

    /// Which of the herd is milked: the first cow or nanny grown.
    fn milked(&self) -> Option<usize> {
        self.beasts.iter().position(|b| b.look.role == Role::Female)
    }

    /// The wild herd of a site, at home.
    pub fn wild(site: &Site) -> Herd {
        let home = DVec2::new(site.home.x as f64 + 0.5, site.home.z as f64 + 0.5);
        Herd::new(site.kind, site.count as usize, Fold::Range { home, reach: v64(RANGE) }, site.home.y as f64, site.seed, site.reason.clone())
    }

    /// `count` kept animals of `kind` inside `pen`, whose ground is about `y`.
    pub fn kept(kind: Kind, count: usize, pen: Pen, y: f64, seed: u32, reason: String) -> Herd {
        Herd::new(kind, count, Fold::Pen(pen), y, seed, reason)
    }

    /// `count` of `kind` loose about `at`, as wild ones range about their home.
    pub fn loose(kind: Kind, count: usize, at: DVec3, seed: u32, reason: String) -> Herd {
        let home = DVec2::new(at.x, at.z);
        Herd::new(kind, count, Fold::Range { home, reach: v64(RANGE * 0.6) }, at.y, seed, reason)
    }

    /// The herd tended as `tend` has it; a driven one in its fold until the hour is
    /// known.
    pub fn tended(mut self, tend: Tend) -> Herd {
        if let Tend::Drove(d) = &tend {
            self.fold = Fold::Pen(d.fold.clone());
            self.focus = d.fold.middle();
        }
        self.tend = Some(tend);
        self
    }

    /// The square of ground it needs read: its corner and width each way, in voxels.
    pub fn ground_wanted(&self) -> (i32, i32, i32, i32) {
        let (lo, hi) = match &self.fold {
            // A driven herd goes all over its pasture, the fold in its corner.
            _ if self.drove().is_some() => {
                let (lo, hi) = self.drove().map_or((DVec2::ZERO, DVec2::ZERO), |d| d.pasture.bounds());
                (lo - DVec2::splat(3.0), hi + DVec2::splat(3.0))
            }
            Fold::Range { home, reach } => {
                let r = reach + v64(self.habits.spread + 6.0);
                (*home - DVec2::splat(r), *home + DVec2::splat(r))
            }
            Fold::Pen(pen) => {
                let (lo, hi) = pen.bounds();
                (lo - DVec2::splat(3.0), hi + DVec2::splat(3.0))
            }
        };
        let (x0, z0) = (lo.x.floor() as i32, lo.y.floor() as i32);
        (x0, z0, hi.x.ceil() as i32 - x0 + 1, hi.y.ceil() as i32 - z0 + 1)
    }

    /// Where its middle is.
    pub fn centre(&self) -> DVec2 {
        if self.beasts.is_empty() {
            return self.focus;
        }
        self.beasts.iter().map(Beast::flat).sum::<DVec2>() / self.beasts.len() as f64
    }

    /// Where it is, with its height.
    pub fn at(&self) -> DVec3 {
        let c = self.centre();
        let y = if self.beasts.is_empty() { self.home_y } else { self.beasts.iter().map(|b| b.pos.y).sum::<f64>() / self.beasts.len() as f64 };
        DVec3::new(c.x, y, c.y)
    }

    fn unit(&mut self) -> f32 {
        let mut x = self.dice;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.dice = x;
        unit(x)
    }

    /// Who the `k`th of the herd is: a male leading most herds, some young among the
    /// beasts, and the rest females; the oxen all grown.
    fn role(&self, k: usize) -> Role {
        use Kind::*;
        let u = unit(hash2(self.seed, k as i32, 0x5011));
        let birds = Shape::of(self.kind).bird();
        if self.kind == Ox {
            return Role::Male;
        }
        if matches!(self.kind, Duck | WildDuck | Goose | WildGoose) {
            return if u < 0.45 { Role::Male } else { Role::Female };
        }
        let male = match self.kind {
            Chicken | Junglefowl => 0.85,
            k if k.wild() => 0.75,
            Reindeer => 0.4,
            _ => 0.25,
        };
        if k == 0 {
            return if u < male { Role::Male } else { Role::Female };
        }
        let young = if birds { 0.0 } else if self.kind.wild() { 0.28 } else { 0.18 };
        if k >= 2 && u < young { Role::Young } else { Role::Female }
    }

    /// Whether a beast can stand on a cell at all.
    fn stands(&self, look: &Look, c: Cell) -> bool {
        let h = &self.habits;
        let need = if look.role == Role::Young { (h.height - 1).max(1) } else { h.height };
        if h.swims && c.water > 0 {
            // Afloat, it needs only air over the water.
            return c.room as i32 >= (c.water as i32 + 1).min(ROOM as i32);
        }
        c.water as i32 <= h.wade && c.room as i32 >= need
    }

    /// Whether a beast can step from one cell to the next: no higher than it climbs, no
    /// deeper than it wades, and with the room it needs.
    fn passes(&self, look: &Look, from: Cell, to: Cell) -> bool {
        let h = &self.habits;
        let level = |c: Cell| if h.swims && c.water > 0 { c.surface() } else { c.floor as i32 };
        self.stands(look, to) && (level(to) - level(from)).abs() <= h.climb
    }

    /// Whether the middle of a beast may be at `p`: inside its pen, if it has one.
    fn allowed(&self, look: &Look, p: DVec2) -> bool {
        let margin = v64(look.width * 0.5 + look.length * 0.25 + 0.1);
        // A driven herd keeps to its pasture, the fold's own hurdles kept to step by
        // step (see `through_fold`).
        if let Some(d) = self.drove() {
            return d.pasture.holds(p, margin);
        }
        match &self.fold {
            Fold::Range { .. } => true,
            Fold::Pen(pen) => pen.holds(p, margin),
        }
    }

    /// The columns a grown beast of the herd can walk to from about `from`, no further
    /// than `radius` voxels from it: so that none is stood up on a ledge or a rock it
    /// could never get down from, or across water from the rest.
    fn reachable(&self, ground: &Ground, from: DVec2, radius: f64) -> HashSet<(i32, i32)> {
        let look = Look::new(self.kind, self.seed, Role::Female);
        let (fx, fz) = (from.x.floor() as i32, from.y.floor() as i32);
        let r = radius.ceil() as i32;
        let within = |x: i32, z: i32| ((x - fx).pow(2) + (z - fz).pow(2)) as f64 <= radius * radius;
        // From the nearest column to `from` that it can stand on.
        let mut start = None;
        'rings: for ring in 0..=r.min(24) {
            for dz in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs().max(dz.abs()) != ring {
                        continue;
                    }
                    let (x, z) = (fx + dx, fz + dz);
                    if ground.cell(x, z).is_some_and(|c| self.stands(&look, c)) {
                        start = Some((x, z));
                        break 'rings;
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        let Some(start) = start else { return seen };
        let mut queue = std::collections::VecDeque::from([start]);
        seen.insert(start);
        while let Some((x, z)) = queue.pop_front() {
            let Some(c) = ground.cell(x, z) else { continue };
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, nz) = (x + dx, z + dz);
                if seen.contains(&(nx, nz)) || !within(nx, nz) {
                    continue;
                }
                if ground.cell(nx, nz).is_some_and(|n| self.passes(&look, c, n)) {
                    seen.insert((nx, nz));
                    queue.push_back((nx, nz));
                }
            }
        }
        seen
    }

    /// Stands the herd up about its focus, on ground each can stand on and walk from
    /// to the rest.
    pub fn stand_up(&mut self, ground: &Ground) {
        self.beasts.clear();
        let spread = v64(self.habits.spread);
        let home_floor = ground.at(self.focus).map_or(self.home_y as i32, |c| c.floor as i32);
        let open = match &self.fold {
            Fold::Range { .. } => self.reachable(ground, self.focus, spread * 1.2 + 4.0),
            Fold::Pen(pen) => {
                let (lo, hi) = pen.bounds();
                self.reachable(ground, pen.middle(), (hi - lo).length() * 0.5 + 2.0)
            }
        };
        for k in 0..self.count {
            let seed = hash2(self.seed, k as i32, 0xbea5);
            let look = Look::new(self.kind, seed, self.role(k));
            let mut placed = None;
            for _ in 0..40 {
                let (a, r) = (self.unit() as f64 * std::f64::consts::TAU, self.unit().sqrt() as f64 * spread);
                let p = match &self.fold {
                    Fold::Range { .. } => self.focus + DVec2::new(a.cos(), a.sin()) * r,
                    Fold::Pen(pen) => {
                        let (lo, hi) = pen.bounds();
                        lo + (hi - lo) * DVec2::new(self.unit() as f64, self.unit() as f64)
                    }
                };
                let Some(c) = ground.at(p) else { continue };
                if !open.contains(&(p.x.floor() as i32, p.y.floor() as i32)) {
                    continue;
                }
                // Not up on a stone or a stump: the ground about it is level with it.
                let level = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
                    .iter()
                    .all(|&(dx, dz)| ground.at(p + DVec2::new(dx, dz)).is_some_and(|n| self.passes(&look, c, n)));
                if self.stands(&look, c) && level && self.allowed(&look, p) && !self.wrong_side(p) && (c.floor as i32 - home_floor).abs() <= 12 {
                    placed = Some((p, c));
                    break;
                }
            }
            let Some((p, c)) = placed else { continue };
            let y = if self.habits.swims && c.water > 0 { c.surface() } else { c.floor as i32 };
            let facing = self.unit() * std::f32::consts::TAU;
            self.beasts.push(Beast::new(look, DVec3::new(p.x, y as f64, p.y), facing, seed));
        }
    }

    /// Moves the herd on by `dt` seconds.
    pub fn update(&mut self, dt: f32, m: &Moment) {
        self.follow(m.time);
        if dt <= 0.0 || self.beasts.is_empty() {
            return;
        }
        let ground = m.ground;
        let h = self.habits;
        let wild = self.kind.wild();
        let flight = v64(h.flight);
        self.calm += dt;
        // The nearest any of them is to the player.
        let near = m.player.map(|p| {
            let d = self.beasts.iter().map(|b| b.pos.distance(p)).fold(f64::MAX, f64::min);
            (p, d)
        });
        if let Some((p, d)) = near
            && wild
            && d < flight
        {
            // Off, all of them: the herd's middle moves away from the player, a good
            // way beyond the distance it keeps; out of its range if it must, rather
            // than be cornered at its edge, as far as its ground was read.
            self.calm = 0.0;
            let centre = self.centre();
            let away = (centre - DVec2::new(p.x, p.z)).normalize_or(DVec2::new(self.drift.cos() as f64, self.drift.sin() as f64));
            self.focus = keep_on(ground, centre + away * flight * 1.2, self.focus);
        }
        // At peace, the middle drifts slowly over the range, turning back from its edge
        // and from ground it cannot go on; driven out of it, it drifts back.
        // Driven, or gathered to be fed, it goes where it is put instead.
        if self.calm > 12.0 && self.tight >= 1.0 {
            self.drift += (self.unit() - 0.5) * 0.6 * dt;
            let pace = v64(0.07) * dt as f64;
            let home = self.fold.keep(self.focus, v64(1.0));
            if home.distance(self.focus) > 1.0 {
                let back = home - self.focus;
                self.drift = back.y.atan2(back.x) as f32;
            }
            let next = self.focus + DVec2::new(self.drift.cos() as f64, self.drift.sin() as f64) * pace;
            let kept = if home.distance(self.focus) > 1.0 { next } else { self.fold.keep(next, v64(1.0)) };
            let footing = ground.at(next).is_some_and(|c| c.water == 0 || h.swims) && !self.wrong_side(next);
            if kept.distance(next) > 1e-6 || !footing {
                self.drift += std::f32::consts::PI * (0.5 + self.unit() * 0.5);
            } else {
                self.focus = next;
            }
        }
        let others: Vec<DVec2> = self.beasts.iter().map(Beast::flat).collect();
        let milked = self.hold.and(self.milked());
        for k in 0..self.beasts.len() {
            let mut b = self.beasts[k].clone();
            match self.hold.filter(|_| milked == Some(k)) {
                Some((spot, yaw)) => self.hold_still(&mut b, spot, yaw, dt),
                None => self.think(&mut b, dt, near, ground),
            }
            let (was, facing_was) = (b.pos, b.facing);
            self.go(&mut b, dt, ground);
            // Keep from crowding the rest: a step aside from any too close.
            let mine = b.flat();
            let room = v64(b.look.reach() * 0.45);
            for (j, &o) in others.iter().enumerate() {
                let d = mine.distance(o);
                if j != k && d < room && d > 1e-6 {
                    let push = (mine - o) / d * (room - d) * (2.0 * dt as f64).min(0.5);
                    if self.nudge(&mut b, push, ground) {
                        // Stepped aside, not slid.
                        let moved = (push.length() / v64(1.0)) as f32;
                        b.step += moved / dt.max(1e-3);
                        if !b.look.shape.treads() {
                            let tau = std::f32::consts::TAU;
                            b.pose.stride = (b.pose.stride + moved / stride_length(&b.look, b.speed.max(h.walk), h) * tau).rem_euclid(tau);
                        }
                    }
                }
            }
            // A hen's or a pig's feet go with all it did this moment: walked, turned and was
            // jostled.
            if b.look.shape.treads() {
                tread(&mut b, was, facing_was, dt, h);
            }
            self.pose(&mut b, dt, ground, near.map(|n| n.0));
            self.beasts[k] = b;
        }
    }

    /// Decides what a beast is about.
    fn think(&mut self, b: &mut Beast, dt: f32, near: Option<(DVec3, f64)>, ground: &Ground) {
        let h = self.habits;
        let wild = self.kind.wild();
        let flight = v64(h.flight);
        let mine = b.flat();
        b.timer -= dt;
        b.clock += dt;
        let threat = near.map(|(p, _)| (p, b.pos.distance(p)));
        if wild {
            match threat {
                // Frightened, or the herd is: away.
                Some((_, d)) if d < flight || (self.calm < 1.0 && d < flight * 2.0) => {
                    if b.act != Act::Flee {
                        b.act = Act::Flee;
                        b.timer = b.range(3.0, 6.0);
                    }
                }
                // Near enough to be watched, heads up.
                Some((_, d)) if d < flight * 1.7 && b.act != Act::Flee => {
                    if b.act != Act::Watch {
                        b.act = Act::Watch;
                        b.goal = None;
                    }
                    b.timer = b.timer.max(b.range(2.0, 5.0));
                }
                _ => {}
            }
        } else if let Some((p, d)) = threat
            && d < flight
            && b.act != Act::Walk
        {
            // Kept, and used to people: out of the way, a few steps.
            let away = (mine - DVec2::new(p.x, p.z)).normalize_or(DVec2::X);
            b.goal = Some(self.fold.keep(mine + away * flight * 1.5, v64(b.look.width)));
            b.act = Act::Walk;
            b.timer = 4.0;
        }
        match b.act {
            Act::Flee => {
                let clear = threat.is_none_or(|(_, d)| d > flight * 1.35);
                if clear && b.timer <= 0.0 {
                    b.act = Act::Watch;
                    b.timer = b.range(3.0, 8.0);
                }
            }
            Act::Watch => {
                if b.timer <= 0.0 && self.calm > 8.0 && threat.is_none_or(|(_, d)| d > flight * 1.7) {
                    b.act = Act::Stand;
                    b.timer = b.range(1.0, 4.0);
                }
            }
            Act::Walk => {
                let arrived = b.goal.is_none_or(|g| g.distance(mine) < v64(0.3));
                if arrived || b.timer <= -20.0 {
                    b.goal = None;
                    b.act = Act::Graze;
                    // Driven, it hardly stops before it is moved on again.
                    b.timer = if self.tight < 1.0 { b.range(0.3, 1.5) } else { b.range(3.0, 12.0) };
                }
            }
            Act::Graze | Act::Stand => {
                let spread = v64(h.spread) * self.tight;
                if self.tight < 1.0 && mine.distance(self.focus) > spread {
                    b.timer = 0.0;
                }
                if b.timer <= 0.0 {
                    let off = mine.distance(self.focus);
                    let u = b.unit();
                    if off > spread || u < 0.4 {
                        b.goal = Some(self.spot_for(b, ground, threat.map(|t| t.0)));
                        b.act = Act::Walk;
                        b.timer = 0.0;
                    } else if u < 0.8 {
                        b.act = Act::Graze;
                        b.timer = b.range(4.0, 14.0);
                    } else {
                        b.act = Act::Stand;
                        b.timer = b.range(2.0, 6.0);
                    }
                }
            }
        }
    }

    /// A spot near the herd's middle for a beast to go to: on water, mostly, for
    /// those that swim.
    fn spot_for(&mut self, b: &mut Beast, ground: &Ground, player: Option<DVec3>) -> DVec2 {
        let spread = v64(self.habits.spread) * self.tight;
        let shy = v64(self.habits.flight * 1.5).max(v64(3.0));
        // A hen among the flock goes a few steps at a time, from where she is.
        let (about, spread) = if b.look.shape == Shape::Fowl && b.flat().distance(self.focus) < spread { (b.flat(), spread.min(v64(1.4))) } else { (self.focus, spread) };
        let mut best = None;
        for _ in 0..8 {
            let (a, r) = (b.unit() as f64 * std::f64::consts::TAU, b.unit().sqrt() as f64 * spread);
            let p = self.fold.keep(about + DVec2::new(a.cos(), a.sin()) * r, v64(b.look.width));
            let Some(c) = ground.at(p) else { continue };
            // Never toward the player: nowhere it would have to pass near them.
            let near_player = player.is_some_and(|q| {
                let q = DVec2::new(q.x, q.z);
                let (from, ab) = (b.flat(), p - b.flat());
                let t = ((q - from).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
                q.distance(from + ab * t) < shy.min(q.distance(from))
            });
            if !self.stands(&b.look, c) || !self.allowed(&b.look, p) || self.wrong_side(p) || near_player {
                continue;
            }
            best = Some(p);
            let wet = c.water > 0;
            if !self.habits.swims || wet == (b.unit() < 0.7) {
                break;
            }
        }
        best.unwrap_or(self.focus)
    }

    /// Moves a beast as its act has it: turning toward where it is going, and stepping
    /// only where the ground lets it.
    fn go(&mut self, b: &mut Beast, dt: f32, ground: &Ground) {
        let h = self.habits;
        let mine = b.flat();
        let (heading, want) = match b.act {
            Act::Flee => {
                // Away from the player and toward where the herd is going.
                let toward = (self.focus - mine).normalize_or_zero();
                let speed = if self.calm < 2.5 { h.run } else { (h.walk + h.run) * 0.5 };
                let dir = if toward.length() > 0.5 { toward } else { DVec2::new(b.facing.cos() as f64, b.facing.sin() as f64) };
                let far = mine.distance(self.focus) < v64(h.spread * 0.5);
                (dir.y.atan2(dir.x) as f32, if far { h.walk } else { speed })
            }
            Act::Walk => match b.goal {
                Some(g) if g.distance(mine) > v64(0.2) => {
                    let d = self.by_gate(mine, g) - mine;
                    // A hen goes in little runs: a dash of a few steps, then walking.
                    let dash = if b.look.shape == Shape::Fowl && (b.clock * 0.9 + b.pace * 11.0).sin() > 0.55 { 2.6 } else { 1.0 };
                    (d.y.atan2(d.x) as f32, h.walk * b.pace * dash)
                }
                _ => (b.facing, 0.0),
            },
            _ => (b.facing, 0.0),
        };
        let pace = want * b.pace.min(1.05);
        let facing_was = b.facing;
        // Speed up and slow down over a moment, not at once.
        let ease = 1.0 - (-dt * 3.0).exp();
        b.speed += (pace - b.speed) * ease;
        let pi = std::f32::consts::PI;
        let turn = (heading - b.facing + pi).rem_euclid(2.0 * pi) - pi;
        let rate = if b.act == Act::Flee { 4.0 } else { 1.8 };
        b.facing += turn.clamp(-rate * dt, rate * dt);
        // Turning on the spot more than it walks.
        let along = (1.0 - turn.abs() / 1.6).max(0.0);
        let mut left = m64((b.speed * along * dt) as f64);
        let mut stuck = false;
        while left > 1e-6 && !stuck {
            let step = left.min(0.5);
            left -= step;
            stuck = true;
            for swerve in [0.0f32, 0.5, -0.5, 1.0, -1.0, 1.6, -1.6] {
                let yaw = b.facing + swerve;
                let dir = DVec2::new(yaw.cos() as f64, yaw.sin() as f64);
                if self.can_move(b, dir * step, ground) {
                    b.pos.x += dir.x * step;
                    b.pos.z += dir.y * step;
                    if swerve != 0.0 {
                        b.facing += swerve.signum() * (rate * dt).min(swerve.abs());
                    }
                    stuck = false;
                    break;
                }
            }
        }
        if stuck {
            b.speed *= 0.5;
            if b.act == Act::Walk {
                b.goal = None;
            }
        }
        // The stride goes round with the ground covered, and with turning on the spot:
        // the feet step round, a little way for each turn.
        let turned = (b.facing - facing_was).abs() * b.look.width * 0.8;
        b.step = turned / dt.max(1e-3);
        // A fowl's and a pig's feet are kept one by one instead (see `tread`).
        if !b.look.shape.treads() {
            let gone = b.speed * along * dt + turned;
            let stride = stride_length(&b.look, b.speed, h);
            b.pose.stride = (b.pose.stride + gone / stride * std::f32::consts::TAU).rem_euclid(std::f32::consts::TAU);
        }
    }

    /// Whether a beast may move by `by` from where it is: the ground under its middle
    /// and under its nose both passable, and inside its pen.
    fn can_move(&self, b: &Beast, by: DVec2, ground: &Ground) -> bool {
        let mine = b.flat();
        let to = mine + by;
        let Some(here) = ground.at(mine) else { return false };
        let Some(there) = ground.at(to) else { return false };
        if !self.passes(&b.look, here, there) || !self.allowed(&b.look, to) || !self.through_fold(&b.look, mine, to) {
            return false;
        }
        let ahead = by.normalize_or_zero() * v64(b.look.reach() * 0.45);
        ground.at(to + ahead).is_some_and(|nose| self.passes(&b.look, there, nose))
    }

    /// Pushes a beast aside by `push`, if the ground lets it go there; whether it did.
    fn nudge(&self, b: &mut Beast, push: DVec2, ground: &Ground) -> bool {
        let ok = self.can_move(b, push, ground);
        if ok {
            b.pos.x += push.x;
            b.pos.z += push.y;
        }
        ok
    }

    /// How a beast holds itself this moment: its head, ears and tail, its gait and its
    /// height on the ground.
    fn pose(&self, b: &mut Beast, dt: f32, ground: &Ground, player: Option<DVec3>) {
        let h = self.habits;
        let ease = |rate: f32| 1.0 - (-dt * rate).exp();
        let (graze, alert) = match b.act {
            Act::Graze => (1.0, 0.0),
            Act::Walk if b.speed < h.walk * 1.2 => (0.25, 0.0),
            Act::Watch => (0.0, 1.0),
            Act::Flee => (0.0, 0.6),
            _ => (0.0, 0.0),
        };
        // A bird pecks: the head goes down and up again, not down and stays. A hen at the
        // ground goes round her own little round: a scratch or two, a foot raking back
        // at a time, a few quick pecks at what she turned up, and a look about.
        let fowl = b.look.shape == Shape::Fowl;
        let round = (b.clock / (3.4 * b.pace) + b.pace * 7.0).fract();
        b.pose.scratch = 0.0;
        let still = b.speed + b.step < 0.05;
        let graze = if fowl && graze > 0.5 {
            if round < 0.28 && still {
                let k = round / 0.28 * 4.0;
                b.pose.scratch = (k.fract() * std::f32::consts::PI).sin() * if (k as i32) % 2 == 0 { 1.0 } else { -1.0 };
                0.2
            } else if round < 0.86 {
                ((b.clock * 2.7 * std::f32::consts::TAU).sin().max(0.0)).sqrt()
            } else {
                0.0
            }
        } else if b.look.shape.bird() && graze > 0.5 {
            (b.clock * 2.3 + b.pace * 9.0).sin().max(0.0)
        } else {
            graze
        };
        b.pose.graze += (graze - b.pose.graze) * ease(if b.look.shape.bird() { 14.0 } else { 2.5 });
        b.pose.alert += (alert - b.pose.alert) * ease(4.0);
        // The head turned: toward whoever it is watching, or looking about.
        let pi = std::f32::consts::PI;
        let look = match (b.act, player) {
            (Act::Watch, Some(p)) => {
                let to = DVec2::new(p.x - b.pos.x, p.z - b.pos.z);
                (((to.y.atan2(to.x) as f32) - b.facing + pi).rem_euclid(2.0 * pi) - pi).clamp(-1.3, 1.3)
            }
            (Act::Stand, _) => (b.clock * 0.45 + b.pace * 5.0).sin() * 0.7,
            _ => 0.0,
        };
        b.pose.look += (look - b.pose.look) * ease(3.0);
        // The tail swishes in slow bursts, and an ear flicks now and then.
        let swish = (b.clock * 0.29 + b.pace * 3.0).sin();
        b.pose.tail = (b.clock * 2.6).sin() * swish.max(0.0);
        let flick = (b.clock * 0.37 + b.pace * 7.0).fract();
        b.pose.ears = if flick < 0.05 { (flick * 20.0 * std::f32::consts::PI).sin() } else { 0.0 };
        // The gait, from how fast it goes.
        let speed = b.speed;
        let gait = gait_of(speed, h);
        let reach = if gait == Gait::Walk { (speed / h.walk.max(0.1)).min(1.0) } else { 1.0 };
        b.pose.gait = gait;
        // Stepping on the spot as it turns or is jostled, as much as walking.
        let reach = reach.max((b.step / h.walk.max(0.1)).min(1.0));
        b.pose.reach = if speed + b.step < 0.05 { 0.0 } else { reach };
        // Wings out as a bird runs; and a hen standing about now and then gives hers a
        // flap and a shake.
        let shake = (b.clock * 0.045 + b.pace * 5.0).fract();
        b.pose.flap = if b.look.shape.bird() && speed > h.walk * 2.0 {
            0.6 + 0.4 * (b.clock * 20.0).sin().abs()
        } else if fowl && b.act != Act::Walk && shake < 0.03 {
            (shake / 0.03 * std::f32::consts::PI).sin() * (0.7 + 0.3 * (b.clock * 24.0).sin().abs())
        } else {
            0.0
        };
        // Down to the ground under it, or up onto the water, and tipped along the slope.
        let mine = b.flat();
        if let Some(c) = ground.at(mine) {
            let afloat = h.swims && c.water > 0;
            let y = if afloat { c.surface() } else { c.floor as i32 } as f64;
            b.pos.y += (y - b.pos.y) * ease(8.0) as f64;
            b.pose.afloat = afloat;
        }
        // Measured a voxel beyond its feet each way, so that a single step under it
        // tips it a little, and the legs take up some of any slope.
        let half = v64(b.look.length * 0.5) + 1.0;
        let dir = DVec2::new(b.facing.cos() as f64, b.facing.sin() as f64);
        let at = |p: DVec2| ground.at(p).map(|c| c.floor as f64);
        let pitch = match (at(mine + dir * half), at(mine - dir * half)) {
            (Some(front), Some(back)) if !b.pose.afloat => ((back - front) / (2.0 * half)).atan().clamp(-0.5, 0.5) as f32 * 0.7,
            _ => 0.0,
        };
        b.pose.pitch += (pitch - b.pose.pitch) * ease(5.0);
    }
}

/// `to`, if it is on the ground; else `fallback`.
fn keep_on(ground: &Ground, to: DVec2, fallback: DVec2) -> DVec2 {
    if ground.at(to).is_some() {
        return to;
    }
    // Pulled in toward the middle of what is known until it is.
    let m = ground.middle();
    (1..=10).map(|k| to + (m - to) * (k as f64 / 10.0)).find(|&q| ground.at(q).is_some()).unwrap_or(fallback)
}

/// How a beast goes at `speed` metres a second.
fn gait_of(speed: f32, h: Habits) -> Gait {
    if speed < h.walk * 1.4 {
        Gait::Walk
    } else if speed < h.run * 0.75 {
        Gait::Trot
    } else {
        Gait::Run
    }
}

/// Moves the feet of a fowl or a pig (`Pose::feet`) with all it did this moment, from
/// standing at `was` facing `facing_was`. The stride goes round with how far the ground
/// under the hip that moved most went, a step of each foot to a round, the feet set down
/// in turn (a pig's in diagonal pairs, `model::pair`): a foot on the ground stays where
/// it was set down, the body going on over it, and a foot in the air is brought to where
/// it will next be set down, ahead along the way the ground under its hip is going, as
/// far ahead as it will end behind. So walking, running, turning on the spot or being
/// jostled aside, each foot is set down and lifted and never slides. Stopped, the feet in
/// the air are put down, and any left out of place are brought in under their hips.
fn tread(b: &mut Beast, was: DVec3, facing_was: f32, dt: f32, h: Habits) {
    let pi = std::f32::consts::PI;
    let n = model::feet_of(&b.look);
    // The animal's own frame at a heading: out to its side, and ahead.
    let side = |f: f32| DVec2::new(f.sin() as f64, -f.cos() as f64);
    let ahead = |f: f32| DVec2::new(f.cos() as f64, f.sin() as f64);
    let to_world = |v: [f32; 3], f: f32| side(f) * v[0] as f64 + ahead(f) * v[2] as f64;
    let to_body = |w: DVec2, f: f32| [w.dot(side(f)) as f32, w.dot(ahead(f)) as f32];
    let (now, then) = (b.flat(), DVec2::new(was.x, was.z));
    let f = b.facing;
    // How far the ground under each hip went, metres, in the frame the animal has now.
    let mut moved = [[0.0f32; 2]; 4];
    for (k, m) in moved.iter_mut().enumerate().take(n) {
        let [x, z] = model::hip(&b.look, k);
        let hip = [x, 0.0, z];
        let gone = (now + to_world(hip, f) * v64(1.0) - then - to_world(hip, facing_was) * v64(1.0)) / v64(1.0);
        *m = to_body(gone, f);
    }
    let most = moved.iter().take(n).map(|m| (m[0] * m[0] + m[1] * m[1]).sqrt()).fold(0.0, f32::max);
    let gait = gait_of(b.speed, h);
    // A shorter step going slowly, so as not to step too slowly either.
    let a = model::step_reach(&b.look, gait) * (most / dt.max(1e-3) / h.walk.max(0.1)).clamp(0.35, 1.0);
    let before = b.pose.stride;
    let moving = most > 1e-5;
    let du = if moving {
        // Half a round sets a foot down at `a` ahead and lifts it at `a` behind.
        pi * most / (2.0 * a)
    } else {
        let into = before.rem_euclid(pi);
        let lifting = if before.rem_euclid(2.0 * pi) < pi { 1 } else { 0 };
        let out_of_place = (0..n).filter(|&k| model::pair(&b.look, k) == lifting).any(|k| {
            let [x, _, z] = b.pose.feet[k];
            (x * x + z * z).sqrt() > a * 0.5
        });
        if into > 1e-4 || out_of_place {
            // Finish the step, and no further.
            (dt * 3.0 * pi).min(pi - into)
        } else {
            0.0
        }
    };
    let lift = model::step_lift(&b.look);
    for (k, m) in moved.iter().enumerate().take(n) {
        let foot = &mut b.pose.feet[k];
        let u = (before + pi * model::pair(&b.look, k) as f32).rem_euclid(2.0 * pi);
        if u < pi {
            // On the ground: it stays where it is in the world while the animal turns and
            // goes on over it.
            let at = to_world(*foot, facing_was);
            let [x, z] = to_body(at, f);
            *foot = [x - m[0], 0.0, z - m[1]];
        } else {
            // In the air, brought on toward where it will be set down, the rest of the
            // way by the end of the step.
            let (target, left) = if moving { ([m[0] / most * a, m[1] / most * a], 2.0 * pi - u) } else { ([0.0, 0.0], 2.0 * pi - u) };
            let t = (du / left.max(1e-6)).min(1.0);
            let q = ((u + du - pi) / pi).min(1.0);
            *foot = [foot[0] + (target[0] - foot[0]) * t, lift * (pi * q).sin().max(0.0), foot[2] + (target[1] - foot[2]) * t];
        }
        // Never further than a leg can reach.
        let r = (foot[0] * foot[0] + foot[2] * foot[2]).sqrt();
        let far = b.look.leg * 1.1;
        if r > far {
            (foot[0], foot[2]) = (foot[0] * far / r, foot[2] * far / r);
        }
    }
    let after = before + du;
    // Ending a step stops on the dot, so that the next starts from the ground.
    let end = (before / pi).floor() * pi + pi;
    b.pose.stride = if !moving && (after - end).abs() < 1e-4 { end } else { after }.rem_euclid(2.0 * pi);
}

/// How far a beast goes in one round of its stride at `speed` metres a second.
fn stride_length(l: &Look, speed: f32, h: Habits) -> f32 {
    let leg = if l.shape.bird() { l.leg * 5.0 } else { l.leg + l.depth * 0.3 };
    let by = if speed < h.walk * 1.4 {
        2.4
    } else if speed < h.run * 0.75 {
        3.2
    } else {
        4.8
    };
    (leg * by).max(0.15)
}

// The settlements' animals tended (#206). Each of these is a pure function of the pen
// as `fauna::kept_about` hands it over and the day, so that the animals here and the
// people who tend them (`villagers`) keep to the same hours in the same places without
// a word passing between them.

/// How long a driven herd takes to come to its gate once it is opened, in hours.
const TO_GATE: f32 = 0.1;
/// How fast a herd is driven, metres a second, at the default length of day (a game hour
/// of a hundred seconds).
const DRIVEN: f32 = 0.5;
/// Half the width of a fold's gate, in metres.
const GATE: f32 = 0.9;

/// A flock or a herd that its settlement folds by night and drives out to graze by day:
/// its fold, a hurdle pen in the corner of its pasture toward the houses with its gate
/// toward the grass; the pasture, the settlement's square of a grazed field; and where
/// on it the herd grazes. World voxels.
#[derive(Clone, Debug, PartialEq)]
pub struct Drove {
    pub key: u64,
    pub kind: Kind,
    pub fold: Pen,
    pub pasture: Pen,
    pub gate: DVec2,
    /// The way out of the gate, toward the grass.
    pub out: DVec2,
    pub graze: DVec2,
}

/// The hours of a drove's day: when its gate is opened, when the herd is out on the
/// pasture, when it is gathered to go back and when the gate is shut on it; and, for
/// cattle and goats, when one of them is milked out on the pasture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hours {
    pub open: f32,
    pub out: f32,
    pub gather: f32,
    pub shut: f32,
    pub milk: Option<(f32, f32)>,
}

/// How a driven herd is held at an hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// In the fold, the gate shut.
    Folded,
    /// Driven out through the gate to the grass.
    Out,
    /// Grazing the pasture.
    Grazing,
    /// Driven back in.
    Back,
}

impl Drove {
    /// The drove of a settlement's pasture, `half` either way about `middle`, the
    /// settlement toward `toward`.
    pub fn of(key: u64, kind: Kind, middle: DVec2, half: DVec2, toward: DVec2) -> Drove {
        let d = toward - middle;
        let ax = if d.x.abs() > d.y.abs() { DVec2::new(d.x.signum(), 0.0) } else { DVec2::new(0.0, if d.y < 0.0 { -1.0 } else { 1.0 }) };
        let (deep, wide) = match kind {
            Kind::Cattle | Kind::Ox | Kind::Pony | Kind::Donkey | Kind::Reindeer => (v64(3.2), v64(4.0)),
            _ => (v64(2.6), v64(3.2)),
        };
        let reach = half.dot(ax.abs());
        let mid = middle + ax * (reach - deep - v64(0.8));
        let size = if ax.x != 0.0 { DVec2::new(deep, wide) } else { DVec2::new(wide, deep) };
        let fold = Pen::rect(mid, size, 0.0, Some(middle));
        let gate = fold.gate_at().unwrap_or(mid - ax * deep);
        Drove { key, kind, fold, pasture: Pen::rect(middle, half, 0.0, None), gate, out: -ax, graze: middle - ax * reach * 0.3 }
    }

    pub fn milked(&self) -> bool {
        matches!(self.kind, Kind::Cattle | Kind::Goat)
    }

    /// Its hours on day `day` (as `villagers::day_number` counts them), when the sun sets
    /// at `sunset`.
    pub fn hours(&self, day: i64, sunset: f32) -> Hours {
        let seed = (self.key as u32) ^ ((self.key >> 32) as u32) ^ (day as u32).wrapping_mul(0x9e37_79b9);
        let d = |k: i32| unit(hash2(seed, k, 0xd40e));
        let metres = (self.graze.distance(self.gate) / VOXELS_PER_METRE as f64) as f32;
        let drive = TO_GATE + metres / DRIVEN / 100.0;
        // Late enough in the morning for a herder from the far side of the houses to be
        // there, out over the dew.
        let open = 7.5 + 0.5 * d(1);
        // Home in good time for its herder to be home before dark: early in winter.
        let gather = (15.8 + 0.5 * d(2)).min(sunset - 3.15 + 0.15 * d(2));
        let out = open + drive;
        Hours { open, out, gather, shut: gather + drive, milk: self.milked().then_some((out + 0.25, out + 0.8)) }
    }

    /// How the herd is held at `hour`, and where its middle is to be.
    pub fn now(&self, h: &Hours, hour: f32) -> (Stage, DVec2) {
        let home = self.fold.middle();
        let along = |a: DVec2, b: DVec2, from: f32, to: f32| a.lerp(b, ((hour - from) / (to - from).max(1e-3)).clamp(0.0, 1.0) as f64);
        if hour < h.open || hour >= h.shut {
            (Stage::Folded, home)
        } else if hour < h.open + TO_GATE {
            (Stage::Out, along(home, self.gate, h.open, h.open + TO_GATE))
        } else if hour < h.out {
            (Stage::Out, along(self.gate, self.graze, h.open + TO_GATE, h.out))
        } else if hour < h.gather {
            (Stage::Grazing, self.graze)
        } else if hour < h.shut - TO_GATE {
            (Stage::Back, along(self.graze, self.gate, h.gather, h.shut - TO_GATE))
        } else {
            (Stage::Back, along(self.gate, home, h.shut - TO_GATE, h.shut))
        }
    }

    /// Where the milked beast stands and the way it faces, and where the milker's stool
    /// stands beside it and the way they face.
    pub fn milking(&self) -> (DVec2, DVec2, DVec2, DVec2) {
        let side = self.out.perp();
        let beast = self.graze + side * v64(2.5);
        (beast, self.out, beast - side * v64(1.0) - self.out * v64(0.3), side)
    }
}

/// When the hens of the pen `key` are fed on day `day`: from and until, in hours.
pub fn feeding(key: u64, day: i64) -> (f32, f32) {
    let seed = (key as u32) ^ ((key >> 32) as u32) ^ (day as u32).wrapping_mul(0x85eb_ca6b);
    let from = 7.3 + 0.9 * unit(hash2(seed, 1, 0xfeed));
    (from, from + 0.25)
}

/// Where whoever feeds the hens of a yard `half` either way about `middle` stands, the
/// house toward `toward`, and the way they face; and where the hens gather to peck at
/// what is thrown, before them.
pub fn feeder(middle: DVec2, half: DVec2, toward: DVec2) -> (DVec2, DVec2, DVec2) {
    let to = (toward - middle).normalize_or(DVec2::X);
    let at = middle + to * (half.min_element() * 0.45);
    (at, -to, at - to * v64(1.4))
}

/// What a kept herd is tended with.
#[derive(Clone, Debug, PartialEq)]
pub enum Tend {
    /// Folded by night and driven out to graze by day.
    Drove(Drove),
    /// Hens fed each morning: their pen's key, and where they gather to be fed.
    Fed(u64, DVec2),
}

/// How the animals a settlement keeps in pen `p` are tended: the flock or herd of each
/// pasture is folded and driven, and the fowl of each yard fed; the pigs and a byre's
/// cattle are let be. Its slot is the low bits of its key (see `fauna::kept_about`).
pub fn tending(p: &worldgen::fauna::Kept) -> Option<Tend> {
    let slot = p.key & 0xfff;
    let flat = |v: glam::Vec2| DVec2::new(v.x as f64, v.y as f64);
    match p.kind {
        Kind::Chicken | Kind::Duck | Kind::Goose if slot < 1000 => {
            let (_, _, hens) = feeder(flat(p.middle), flat(p.half), flat(p.gate_toward));
            Some(Tend::Fed(p.key, hens))
        }
        _ if (1000..2000).contains(&slot) => Some(Tend::Drove(Drove::of(p.key, p.kind, flat(p.middle), flat(p.half), flat(p.gate_toward)))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level ground, `side` voxels across about the origin, at height 10, with what
    /// `f` makes of any column.
    fn ground(side: i32, f: impl Fn(i32, i32) -> Option<Cell>) -> Ground {
        Ground::from_fn(-side / 2, -side / 2, side, side, |x, z| f(x, z).unwrap_or(Cell::open(10)))
    }

    fn site(kind: Kind, n: u8) -> Site {
        Site { kind, home: glam::IVec3::new(0, 10, 0), count: n, seed: 77, square: (0, 0), reason: "a test".into() }
    }

    fn run(herd: &mut Herd, g: &Ground, player: Option<DVec3>, seconds: f32, mut each: impl FnMut(&Herd)) {
        let dt = 1.0 / 30.0;
        for _ in 0..(seconds / dt) as u32 {
            herd.update(dt, &Moment { ground: g, player, time: None });
            each(herd);
        }
    }

    #[test]
    fn a_wild_herd_backs_away_from_a_player_who_comes_close() {
        for kind in Kind::WILD {
            let g = ground(400, |_, _| None);
            let mut herd = Herd::wild(&site(kind, 6));
            herd.stand_up(&g);
            assert!(!herd.beasts.is_empty(), "{}", kind.word());
            run(&mut herd, &g, None, 5.0, |_| {});
            let start = herd.centre();
            // The player walks up to within a few metres of the middle.
            let flight = v64(kind.habits().flight);
            let player = DVec3::new(start.x + flight * 0.4, 10.0, start.y);
            let before = herd.beasts.iter().map(|b| b.pos.distance(player)).fold(f64::MAX, f64::min);
            run(&mut herd, &g, Some(player), 6.0, |_| {});
            let after = herd.beasts.iter().map(|b| b.pos.distance(player)).fold(f64::MAX, f64::min);
            assert!(after > before + v64(3.0), "{}: nearest {:.1} m, then {:.1} m", kind.word(), before / v64(1.0), after / v64(1.0));
            assert!(herd.beasts.iter().all(|b| b.pos.distance(player) > before.min(flight * 0.4)), "{}: one came nearer", kind.word());
            // Left alone, they settle to grazing again.
            run(&mut herd, &g, None, 60.0, |_| {});
            assert!(herd.beasts.iter().any(|b| matches!(b.act, Act::Graze | Act::Stand | Act::Walk)), "{} never settle", kind.word());
        }
    }

    #[test]
    fn nothing_comes_at_the_player() {
        // Whatever it is, however near the player stands, none of them moves closer.
        for kind in Kind::ALL {
            let g = ground(300, |_, _| None);
            let mut herd = Herd::loose(kind, 6, DVec3::new(0.0, 10.0, 0.0), 5, String::new());
            herd.stand_up(&g);
            let player = DVec3::new(v64(2.0), 10.0, 0.0);
            let mut was: Vec<f64> = herd.beasts.iter().map(|b| b.pos.distance(player)).collect();
            let mut closer = 0.0f64;
            run(&mut herd, &g, Some(player), 20.0, |h| {
                for (k, b) in h.beasts.iter().enumerate() {
                    let d = b.pos.distance(player);
                    if d < v64(1.5) {
                        closer = closer.max(was[k] - d);
                    }
                    was[k] = d;
                }
            });
            assert!(closer < v64(0.3), "{} came {closer} voxels nearer", kind.word());
        }
    }

    #[test]
    fn herds_keep_out_of_deep_water_off_cliffs_and_away_from_trunks() {
        // A lake to the east, a crag to the north standing 5 voxels up, and a trunk.
        let lake = |x: i32, _z: i32| x > 20;
        let crag = |_x: i32, z: i32| z < -15;
        let trunk = |x: i32, z: i32| (x + 8).abs() <= 1 && (z - 6).abs() <= 1;
        let g = ground(200, |x, z| {
            if lake(x, z) {
                Some(Cell { floor: 6, water: 4, room: 12 })
            } else if crag(x, z) {
                Some(Cell::open(15))
            } else if trunk(x, z) {
                Some(Cell::open(40))
            } else {
                None
            }
        });
        for kind in Kind::ALL {
            let swims = kind.habits().swims;
            let mut herd = Herd::loose(kind, 8, DVec3::new(0.0, 10.0, 0.0), 3, String::new());
            herd.stand_up(&g);
            // A player coming from the west and south drives them toward all of it.
            let mut t = 0.0;
            let dt = 1.0 / 30.0;
            for _ in 0..(90.0 / dt) as u32 {
                t += dt;
                let player = DVec3::new(-60.0 + (t as f64 * 3.0) % 80.0, 10.0, 30.0 - (t as f64 * 1.5) % 40.0);
                herd.update(dt, &Moment { ground: &g, player: Some(player), time: None });
                for b in &herd.beasts {
                    let (x, z) = (b.pos.x.floor() as i32, b.pos.z.floor() as i32);
                    assert!(!trunk(x, z), "{} walked into a trunk", kind.word());
                    assert!(!crag(x, z) || lake(x, z) || kind.habits().climb >= 5, "{} went up a crag", kind.word());
                    assert!(swims || !lake(x, z), "{} waded into deep water at {x} {z}", kind.word());
                }
            }
        }
    }

    #[test]
    fn kept_animals_stay_inside_their_pen() {
        for kind in Kind::KEPT {
            let g = ground(200, |x, z| (x > 10 && z > 0).then_some(Cell { floor: 9, water: 1, room: 12 }));
            let pen = Pen::rect(DVec2::new(4.0, 2.0), DVec2::new(v64(4.0), v64(3.0)), 0.4, Some(DVec2::new(40.0, 0.0)));
            let mut herd = Herd::kept(kind, 6, pen.clone(), 10.0, 11, String::new());
            herd.stand_up(&g);
            assert!(herd.beasts.len() >= 4, "only {} {} stood in the pen", herd.beasts.len(), kind.word());
            let mut t = 0.0f64;
            run(&mut herd, &g, None, 1.0, |_| {});
            let dt = 1.0 / 30.0;
            for _ in 0..(120.0 / dt) as u32 {
                t += dt as f64;
                // Someone walking round and through it.
                let player = DVec3::new(4.0 + (t * 0.7).cos() * 12.0, 10.0, 2.0 + (t * 0.7).sin() * 9.0);
                herd.update(dt, &Moment { ground: &g, player: Some(player), time: None });
                for b in &herd.beasts {
                    assert!(pen.inside(b.flat()), "a {} got out of its pen at {:?}", kind.word(), b.pos);
                }
            }
            // They do move about in it.
            assert!(herd.beasts.iter().any(|b| b.pose.stride != 0.0), "{} never moved", kind.word());
        }
    }

    #[test]
    fn a_driven_herd_is_out_on_its_pasture_by_mid_morning_and_folded_by_evening() {
        // A pasture 18 m across, the settlement off to the east.
        let g = ground(200, |_, _| None);
        let (middle, half) = (DVec2::new(0.0, 0.0), DVec2::splat(v64(9.0)));
        for kind in [Kind::Sheep, Kind::Cattle, Kind::Goat] {
            let drove = Drove::of(0x1234_5678_0000_03e9, kind, middle, half, DVec2::new(400.0, 10.0));
            let (day, sunset) = (40, 18.6);
            let h = drove.hours(day, sunset);
            let pen = drove.pasture.clone();
            let mut herd = Herd::kept(kind, 6, pen, 10.0, 5, String::new()).tended(Tend::Drove(drove.clone()));
            let mut hour = 6.0f32;
            let dt = 1.0 / 30.0;
            // At dawn, in the fold.
            herd.follow(Some(Time { day, hour, sunset }));
            herd.stand_up(&g);
            assert!(herd.beasts.len() >= 4, "only {} {} stood up", herd.beasts.len(), kind.word());
            let step = |herd: &mut Herd, hour: &mut f32, until: f32| {
                while *hour < until {
                    herd.update(dt, &Moment { ground: &g, player: None, time: Some(Time { day, hour: *hour, sunset }) });
                    // An hour of the game's day goes by in a hundred seconds.
                    *hour += dt / 100.0;
                }
            };
            step(&mut herd, &mut hour, 6.2);
            assert!(herd.beasts.iter().all(|b| drove.fold.inside(b.flat())), "{}: out of the fold at dawn", kind.word());
            // Driven out through the gate, and by mid-morning all out on the grass.
            hour = h.open - 0.05;
            step(&mut herd, &mut hour, 10.0);
            for b in &herd.beasts {
                assert!(!drove.fold.inside(b.flat()) && drove.pasture.inside(b.flat()), "{}: one not out at mid-morning, at {:?}", kind.word(), b.pos);
            }
            // Gathered and driven home, the gate shut on them by evening.
            hour = h.gather - 0.05;
            step(&mut herd, &mut hour, h.shut + 0.4);
            for b in &herd.beasts {
                assert!(drove.fold.inside(b.flat()), "{}: one not folded in the evening, at {:?}", kind.word(), b.pos);
            }
        }
    }

    #[test]
    fn hens_scratch_and_peck_and_step_rather_than_slide() {
        let g = ground(200, |_, _| None);
        let pen = Pen::rect(DVec2::ZERO, DVec2::new(v64(1.4), v64(1.4)), 0.0, None);
        let mut herd = Herd::kept(Kind::Chicken, 5, pen.clone(), 10.0, 5, String::new());
        herd.stand_up(&g);
        let mut was: Vec<(DVec3, f32, f32)> = herd.beasts.iter().map(|b| (b.pos, b.pose.stride, b.pose.graze)).collect();
        let (mut scratched, mut pecks, mut slid) = (0, 0, Vec::new());
        run(&mut herd, &g, None, 120.0, |h| {
            for (b, w) in h.beasts.iter().zip(was.iter_mut()) {
                let moved = DVec2::new(b.pos.x - w.0.x, b.pos.z - w.0.z).length() / v64(1.0);
                if moved > 0.004 && b.pose.stride == w.1 {
                    slid.push(moved);
                }
                if b.pose.scratch.abs() > 0.5 {
                    scratched += 1;
                }
                if b.pose.graze > 0.6 && w.2 <= 0.6 {
                    pecks += 1;
                }
                assert!(pen.inside(b.flat()), "a hen got out of her run at {:?}", b.pos);
                *w = (b.pos, b.pose.stride, b.pose.graze);
            }
        });
        assert!(slid.is_empty(), "hens slid {} times, as far as {:?} m", slid.len(), slid.iter().fold(0.0f64, |a, &b| a.max(b)));
        assert!(scratched > 30 && pecks > 20, "{scratched} moments scratching, {pecks} pecks");
    }

    /// Kept `kept` about a pen of `pen` metres for `seconds`, and a wild herd of `wild`
    /// running from someone come among them for a few: how far they went and turned, the
    /// gaits they went at, and how far their planted feet slid under them against how far
    /// the ground they were planted on was gone over, all in metres.
    fn feet_kept_pace(kept: Kind, pen: f32, seconds: f32, wild: Kind) -> (f64, f32, HashSet<Gait>, f64, f64) {
        let pi = std::f32::consts::PI;
        // Where each foot is drawn, in world voxels: a hen's the last block of each leg,
        // a pig's its trotters, the last four boxes.
        let feet_of = |b: &Beast| {
            let mut out = Vec::new();
            model::draw(&b.look, b.pos, b.facing, &b.pose, DVec3::ZERO, &mut out);
            let n = out.len();
            let at = if model::feet_of(&b.look) == 4 { [n - 4, n - 3, n - 2, n - 1] } else { [n - 4, n - 1, n - 1, n - 1] };
            at.map(|k| DVec2::new(out[k].pos[0] as f64, out[k].pos[2] as f64))
        };
        let g = ground(400, |_, _| None);
        let fold = Pen::rect(DVec2::ZERO, DVec2::new(v64(pen), v64(pen)), 0.0, None);
        let mut home = Herd::kept(kept, 6, fold, 10.0, 7, String::new());
        home.stand_up(&g);
        let mut wild = Herd::wild(&site(wild, 6));
        wild.stand_up(&g);
        let near = wild.beasts[0].pos;
        let (mut went, mut planted, mut slid, mut turned) = (0.0f64, 0.0f64, 0.0f64, 0.0f32);
        let mut gaits = HashSet::new();
        for (herd, player, seconds) in [(&mut home, None, seconds), (&mut wild, Some(near), 12.0)] {
            let mut was: Vec<(Beast, [DVec2; 4])> = herd.beasts.iter().map(|b| (b.clone(), feet_of(b))).collect();
            run(herd, &g, player, seconds, |h| {
                for (b, (w, at)) in h.beasts.iter().zip(was.iter_mut()) {
                    let now = feet_of(b);
                    let moved = DVec2::new(b.pos.x - w.pos.x, b.pos.z - w.pos.z).length();
                    went += moved;
                    turned += (b.facing - w.facing).abs();
                    if moved > 1e-4 {
                        gaits.insert(b.pose.gait);
                    }
                    for k in 0..model::feet_of(&b.look) {
                        // On the ground the whole moment: through the first half of its
                        // round both before and after, and not scratching.
                        let p = pi * model::pair(&b.look, k) as f32;
                        let (u0, u1) = ((w.pose.stride + p).rem_euclid(2.0 * pi), (b.pose.stride + p).rem_euclid(2.0 * pi));
                        if u0 < pi && u1 < pi && u1 >= u0 && b.pose.scratch == 0.0 && w.pose.scratch == 0.0 {
                            planted += moved;
                            slid += now[k].distance(at[k]);
                        }
                    }
                    (*w, *at) = (b.clone(), now);
                }
            });
        }
        (went / v64(1.0), turned, gaits, slid / v64(1.0), planted / v64(1.0))
    }

    #[test]
    fn a_hens_feet_keep_pace_with_the_ground_she_covers_and_never_slide() {
        // Hens about their run, walking, dashing, turning and jostling; and junglefowl
        // running from someone come among them.
        let (went, turned, gaits, slid, planted) = feet_kept_pace(Kind::Chicken, 3.0, 90.0, Kind::Junglefowl);
        assert!(went > 40.0, "the birds went only {went} m");
        assert!(turned > 20.0, "the birds turned only {turned} radians");
        assert!(gaits.len() == 3, "only {gaits:?}");
        // The body goes on over the planted foot as far as the stride says the step
        // carries it, so the foot slides by no more than a hair of what is covered.
        assert!(slid < planted * 0.03, "planted feet slid {slid:.3} m while the birds went {planted:.3} m over them");
    }

    #[test]
    fn a_pigs_trotters_keep_pace_with_the_ground_and_never_slide() {
        // Pigs about their sty, walking, turning and jostling; and wild boar running from
        // someone come among them. A pig's feet go down in diagonal pairs, each pair
        // planted as the other is lifted.
        let (went, turned, gaits, slid, planted) = feet_kept_pace(Kind::Pig, 6.0, 120.0, Kind::Boar);
        assert!(went > 30.0, "the pigs went only {went} m");
        assert!(turned > 10.0, "the pigs turned only {turned} radians");
        assert!(gaits.len() >= 2, "only {gaits:?}");
        assert!(slid < planted * 0.03, "planted trotters slid {slid:.3} m while the pigs went {planted:.3} m over them");
    }

    #[test]
    fn a_pen_knows_its_inside_and_its_gate() {
        let pen = Pen::rect(DVec2::ZERO, DVec2::new(10.0, 5.0), 0.0, Some(DVec2::new(0.0, 30.0)));
        assert!(pen.inside(DVec2::new(9.0, 4.0)) && !pen.inside(DVec2::new(11.0, 0.0)));
        assert!(pen.holds(DVec2::ZERO, 4.0) && !pen.holds(DVec2::new(9.0, 0.0), 2.0));
        let gate = pen.gate_at().unwrap();
        assert!((gate - DVec2::new(0.0, 5.0)).length() < 1e-9, "{gate}");
        assert!((pen.area() - 200.0 / 6.25).abs() < 1e-9);
    }
}
