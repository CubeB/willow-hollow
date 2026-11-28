//! Villagers walking to their neighbours and back (#217): to the next settlement's market
//! with goods, on an errand to its smithy or mill, or to see kin or a friend there, along
//! the trails between, and home before dark.
//!
//! Who goes where on a day is worldgen's (`settlements::visits`), from the settlement and
//! the day alone. Here a trip becomes a change to that person's day: from wherever they
//! are when they set off they walk to their green, and from there they are away
//! ([`Going`], in [`Plan::trip`]) until they are back on it, then home and on with their
//! evening. While they are away nothing of their own settlement draws them; [`Trips`]
//! does, from the trip and the clock alone: along the road (the ground underfoot found
//! once, as the settlers' is), and at the other end walking in from its green along its
//! lanes to their kin's door, a stall of its market, its tavern or a smithy, and back.
//!
//! Someone on the road is one of their settlement's people as anywhere else, and a figure
//! like the rest (`Figure`): seen, greeted and talked with the same way. So their own
//! settlement's people must be about wherever they may be seen: [`Trips::wanted`] asks for
//! the settlements whose people walk near the player today, from each continent's roads
//! and trips, worked out once on a thread of their own without making anyone.
//!
//! What it costs a frame: for each of the few people away from a settlement about, a look
//! along their road (a binary search of its points) or along their walk at the other end,
//! which is found once and kept.

use std::{
    collections::HashMap,
    sync::Arc,
    thread::JoinHandle,
};

use glam::{DVec3, Vec2, Vec3};
use worldgen::{
    continent::Continent,
    macro_layout::{MACRO_SIZE, cell_of},
    names::folk,
    noise::hash2,
    scale::m,
    settlements::{
        layout::Purpose,
        visits::{self, Someone},
        years::Lives,
    },
    world::GameWorld,
};

// The talk (#218) speaks of these, through `Villagers::ties`, `trip` and `visiting`.
#[allow(unused_imports)]
pub use worldgen::settlements::visits::{Link, Tie, Why};

use super::{
    Figure, Near, Stopped, Who,
    day::{self, PACE, Plan, Stay},
    lanes::{Walk, flat},
    motion,
    town::{AWAY, Resident, Role, Spot, Town},
};
use crate::character::{self, Task};

/// The least while they stand on the green as they set off or come back, in hours.
const ON_GREEN: f32 = 0.03;
/// The least while worth the walk, at the other end, in hours.
const LEAST_THERE: f32 = 0.6;
/// How near a road the player comes for its walkers' settlement to be wanted, beyond
/// sight of them, in metres: room to come up before they are seen.
const ROAD_NEAR: f32 = 80.0;

/// What a settlement's people have to do with their neighbours (worldgen's
/// `visits::Abroad`): the roads to those near enough to walk to, and the ties its people
/// have in any settlement near, each with what is known of the other one without making
/// their settlement's people.
#[derive(Clone, Debug, Default)]
pub struct Abroad {
    pub out: visits::Abroad,
    /// For each of `out.ties`, in its order.
    #[allow(dead_code)]
    pub others: Vec<Other>,
}

/// What is known of someone a tie goes to without making the people of their settlement:
/// its name, and their household's family name, as their home stands in the year (None
/// where nobody lives in it that year).
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub town: String,
    pub family: Option<String>,
}

impl Abroad {
    /// Settlement `k`'s, as its neighbours' homes stand in the year `lives` is for.
    pub fn of(c: &Continent, k: usize, lives: &Lives) -> Abroad {
        let net = &c.trails;
        let out = visits::Abroad::of(net, &visits_ways(c), k);
        let others = out.ties.iter().map(|l| other_of(c, lives, if l.a.settlement == k { l.b } else { l.a })).collect();
        Abroad { out, others }
    }
}

/// The trails of `c` as a graph between its settlements.
fn visits_ways(c: &Continent) -> worldgen::settlements::travel::Ways {
    worldgen::settlements::travel::Ways::of(&c.trails)
}

/// What is known of `o` without making their settlement's people: the household's family
/// name is the one `Town::people` gives it, from its home's seed as it is rebuilt.
fn other_of(c: &Continent, lives: &Lives, o: Someone) -> Other {
    let net = &c.trails;
    let town = net.names.settlement(o.settlement).map_or_else(|| "the next village".to_string(), |p| p.name.clone());
    let family = net.settlements.get(o.settlement).zip(net.layouts.get(o.settlement)).and_then(|(s, layout)| {
        let plot = layout.plots.start + o.home;
        if !lives.standing(plot) {
            return None;
        }
        let seed = hash2(s.seed ^ 0x9e09_1e5, o.home as i32, 1);
        let rebuilt = lives.generation(plot);
        let seed = if rebuilt == 0 { seed } else { hash2(seed, rebuilt as i32, 0x5e8a) };
        Some(folk::family_name(seed, net.names.tongue_at(s.at())))
    });
    Other { town, family }
}

/// Someone's trip today, fitted into their day: where to, why and whom to see, by which of
/// their settlement's roads (an index in `Abroad::out.roads`), and the hours they leave
/// their green, come to the other's, leave it, and are back on their own. On the day they
/// set off on a trip that stays the night they are away from `out` to the end of the day
/// (`leave` and `back` 24); on the day they come home they are away from its start (`out`
/// and `there` 0).
#[derive(Clone, Debug, PartialEq)]
pub struct Going {
    pub to: usize,
    pub town: String,
    pub why: Why,
    pub host: Option<Someone>,
    pub road: usize,
    pub out: f32,
    pub there: f32,
    pub leave: f32,
    pub back: f32,
    pub night: Night,
}

/// Whether a trip has a night away in it, and which side of it today is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Night {
    /// There and back in the day.
    None,
    /// Set off today; they sleep there tonight.
    Away,
    /// Slept there last night; home today.
    Over,
}

/// When those staying the night go indoors at the other end, and come out in the morning.
const NIGHT_IN: f32 = 20.8;
const UP: f32 = 6.2;

impl Going {
    /// Whether they are away from their own settlement at `hour`.
    pub fn away(&self, hour: f32) -> bool {
        (self.out..self.back).contains(&hour) || (self.back >= 24.0 && hour >= self.out)
    }
}

/// Whether the day `plan` has them away at `hour`, on the road or at the other end.
pub fn away_now(plan: &Plan, hour: f32) -> bool {
    plan.trip.as_ref().is_some_and(|g| g.away(hour))
}

/// Whether `r` of `town` can go on a trip for `why` on `day`: not a child or the
/// innkeeper, nor anyone the day has at something nobody else would do (keeping a stall,
/// driving the flock, feeding the hens, out at the logging camp all week), nor anyone
/// whose work is out in the land on a working day; and an elder only to see someone.
fn free(town: &Town, r: &Resident, why: Why, day: i64) -> bool {
    let role = match r.role {
        Role::Worker | Role::Homemaker | Role::Seller => true,
        Role::Elder => !why.work(),
        Role::Child | Role::Innkeeper | Role::Visitor => false,
    };
    let rest = day::weekday(day) == day::REST_DAY;
    role && town.keeps_on(r.n, day).is_none()
        && town.drives(r.n).is_none()
        && !town.hens.iter().any(|h| h.feeder == Some(r.n))
        && !town.stays_out(r)
        && (rest || !town.works_out(r))
}

/// The one of `town` that the trip `t`, set off on `day`, is of, if they can go on it.
fn traveller<'a>(town: &'a Town, t: &visits::Trip, day: i64) -> Option<&'a Resident> {
    let r = town.residents.iter().find(|r| r.home == t.who.home && r.member == t.who.member && r.role != Role::Visitor)?;
    free(town, r, t.why, day).then_some(r)
}

/// Cuts the trips of `town`'s people on `day` (from the world's first; `date` the time of
/// year) into their `plans`: what follows in their day from when they set off is given up
/// until they are home again, and a day trip that cannot be made there and back with a
/// while there before dusk is let go. Those who stayed the night away come home in the
/// afternoon, and are not about before. Nobody but the trip changes in anyone's day.
pub fn away(town: &Town, day: i64, date: f32, plans: &mut [Plan]) {
    let fitted = |r: &Resident, plans: &mut [Plan], f: Option<(Vec<Stay>, Going)>| {
        if let Some((stays, going)) = f {
            log::debug!(target: "game::villagers::trips", "{}", locate(town, r, &going));
            plans[r.n] = Plan { stays, trip: Some(going) };
        }
    };
    for t in town.abroad.out.homecomings(day) {
        let Some(r) = traveller(town, &t, day - 1) else { continue };
        if plans.get(r.n).is_some_and(|p| p.trip.is_none() && p.stays.len() >= 2) {
            let f = fit_home(town, r, &plans[r.n], &t, date);
            fitted(r, plans, f);
        }
    }
    for t in town.abroad.out.trips(day) {
        let Some(r) = traveller(town, &t, day) else { continue };
        if plans.get(r.n).is_some_and(|p| p.trip.is_none() && p.stays.len() >= 2) {
            let f = fit(town, r, &plans[r.n], &t, date);
            fitted(r, plans, f);
        }
    }
}

/// Where and when to see `r` of `town` on the road on the trip `g`: a line for the log,
/// with a place to stand on the road ahead of them halfway along their walk today, looking
/// back at them, ready for `--over`, `--look` and `--time`.
pub fn locate(town: &Town, r: &Resident, g: &Going) -> String {
    let road = &town.abroad.out.roads[g.road];
    let half = road.length() * 0.5;
    let homeward = g.night == Night::Over;
    let (p, _) = road.at(half);
    let (q, _) = road.at(if homeward { half - m(14.0) } else { half + m(14.0) });
    let look = (p.z - q.z).atan2(p.x - q.x).to_degrees().rem_euclid(360.0);
    let world = |v: Vec3| town.origin + v.as_dvec3();
    let (pw, qw) = (world(p), world(q));
    let when = if homeward { (g.leave + g.back) * 0.5 } else { (g.out + g.there) * 0.5 };
    format!(
        "{} of {} goes {} to {} ({:?}): leaves the green {:.2}, there {:.2} to {:.2}, back {:.2}; halfway at {when:.2}, at {:.0},{:.0}: --over {:.0},{:.0},2 --look {look:.0},-4 --time {when:.2}",
        r.person.name, town.name, g.why.word(), g.town, g.night, g.out, g.there, g.leave, g.back, pw.x, pw.z, qw.x, qw.z
    )
}

/// The stay on their own green they leave from and come back to, and the spot they are
/// taken to be at while away (`town::AWAY`, out of sight), at `task`.
fn greens(town: &Town, task: Task) -> (Stay, Spot) {
    let green = Spot::new(town.centre, Vec2::X, Task::Stand);
    (Stay { place: town.green_place, spot: green, arrive: 0.0, leave: 0.0 }, Spot { inside: Some(AWAY), task, ..green })
}

/// How long it takes in hours to walk from stay `a` to `spot` at `place` of `town`.
fn walk_hours(town: &Town, a: &Stay, place: usize, spot: &Spot) -> f32 {
    town.walk_length((a.place, &a.spot), (place, spot)) / PACE
}

/// Home by dusk on `date`, as those who work out in the land are (day.rs).
fn dusk(date: f32) -> f32 {
    (day::sunset(date) - 0.4).min(18.2)
}

/// `new` with, after it, `r`'s coming back onto their own green at `back`, the walk home,
/// and the rest of the day `plan` had for them from its `after`th stay that they can still
/// come to from home after a while there; the bed at the least.
fn home_again(town: &Town, r: &Resident, plan: &Plan, after: usize, back: f32, mut new: Vec<Stay>) -> Option<Vec<Stay>> {
    let stays = &plan.stays;
    let (green, _) = greens(town, Task::Stand);
    new.push(Stay { arrive: back, leave: back + ON_GREEN, ..green });
    let place = town.plots.get(r.home)?.place;
    let inside = town.inside_spot(r.home, r.member, Task::Stand);
    let mut home = Stay { place, spot: inside, arrive: back + ON_GREEN + walk_hours(town, &green, place, &inside), leave: 24.0 };
    let last = stays[stays.len() - 1];
    let next = (after..stays.len()).find(|&j| stays[j].arrive >= home.arrive + 0.3 + walk_hours(town, &home, stays[j].place, &stays[j].spot));
    match next {
        Some(j) => {
            home.leave = stays[j].arrive - walk_hours(town, &home, stays[j].place, &stays[j].spot);
            new.push(home);
            new.extend_from_slice(&stays[j..]);
        }
        None => {
            let walk = walk_hours(town, &home, last.place, &last.spot);
            home.leave = (home.arrive + 0.3).max(last.arrive.min(23.5) - walk);
            let bed_at = home.leave + walk;
            new.push(home);
            new.push(Stay { arrive: bed_at, leave: 24.0, ..last });
        }
    }
    Some(new)
}

/// The name of settlement `k` as `town`'s people know it.
fn name_of(town: &Town, k: usize) -> String {
    town.neighbours.iter().find(|n| n.k == k).map_or_else(|| "the next village".to_string(), |n| n.name.clone())
}

/// `r`'s day `plan` with trip `t` set off on today cut into it, and the trip as fitted;
/// None if a day trip cannot be made there and back before dusk with a while there.
fn fit(town: &Town, r: &Resident, plan: &Plan, t: &visits::Trip, date: f32) -> Option<(Vec<Stay>, Going)> {
    let road = town.abroad.out.roads.get(t.road)?;
    let hours = road.length() / PACE;
    let stays = &plan.stays;
    let (green, away) = greens(town, Task::Stand);
    // They set off from where their day has them when it is time, once up.
    let i = stays.iter().rposition(|s| s.arrive <= t.set_off).unwrap_or(0).max(1).min(stays.len() - 1);
    let from = stays[i];
    if from.spot.inside == Some(AWAY) {
        return None;
    }
    let set_off = t.set_off.max(from.arrive + 0.05);
    let on_green = set_off + walk_hours(town, &from, green.place, &green.spot);
    let out = on_green + ON_GREEN;
    let there = out + hours;
    let mut new: Vec<Stay> = stays[..=i].to_vec();
    new[i].leave = set_off;
    new.push(Stay { arrive: on_green, leave: out, ..green });
    let going = |leave: f32, back: f32, night: Night| Going { to: t.to, town: name_of(town, t.to), why: t.why, host: t.host, road: t.road, out, there, leave, back, night };
    if t.overnight {
        // Away to the end of the day, abed there from the evening.
        let night = NIGHT_IN.max(there + 0.5);
        new.push(Stay { spot: away, arrive: out, leave: night, ..green });
        new.push(Stay { spot: Spot { task: Task::Lie, ..away }, arrive: night, leave: 24.0, ..green });
        return Some((new, going(24.0, 24.0, Night::Away)));
    }
    let home_place = town.plots.get(r.home)?.place;
    let inside = town.inside_spot(r.home, r.member, Task::Stand);
    let latest = dusk(date) - walk_hours(town, &green, home_place, &inside) - ON_GREEN;
    let stay = t.stay.min(latest - hours - there);
    if stay < LEAST_THERE {
        return None;
    }
    let leave = there + stay;
    let back = leave + hours;
    new.push(Stay { spot: away, arrive: out, leave: back, ..green });
    Some((home_again(town, r, plan, i + 1, back, new)?, going(leave, back, Night::None)))
}

/// `r`'s day `plan` with the walk home from a night away on trip `t` cut into it: away
/// from the start of the day, abed there until the morning, home before dusk, and on with
/// what their day had for them after.
fn fit_home(town: &Town, r: &Resident, plan: &Plan, t: &visits::Trip, date: f32) -> Option<(Vec<Stay>, Going)> {
    let road = town.abroad.out.roads.get(t.road)?;
    let hours = road.length() / PACE;
    let (green, away) = greens(town, Task::Stand);
    let home_place = town.plots.get(r.home)?.place;
    let inside = town.inside_spot(r.home, r.member, Task::Stand);
    let latest = dusk(date) - walk_hours(town, &green, home_place, &inside) - ON_GREEN;
    let leave = t.homeward.min(latest - hours).max(4.0);
    let back = leave + hours;
    let up = UP.min(leave);
    let new = vec![Stay { spot: Spot { task: Task::Lie, ..away }, arrive: 0.0, leave: up, ..green }, Stay { spot: away, arrive: up, leave: back, ..green }];
    let stays = home_again(town, r, plan, 1, back, new)?;
    Some((stays, Going { to: t.to, town: name_of(town, t.to), why: t.why, host: t.host, road: t.road, out: 0.0, there: 0.0, leave, back, night: Night::Over }))
}

/// Where someone on trip `g` goes at the other end, `d`: their kin's door, a place before
/// a stall a few rows back, a seat in the tavern, before a smithy's or mill's door, or on
/// the green; `salt` sets which.
fn there_spot(d: &Town, g: &Going, salt: u32) -> (usize, Spot) {
    let door = |i: usize| -> Option<(usize, Spot)> {
        let b = d.plots.get(i)?;
        (b.place != d.green_place).then(|| {
            let at = d.places[b.place].at + Vec3::new(b.out.x, 0.0, b.out.y) * 1.1;
            (b.place, Spot::new(at, -b.out, Task::Talk))
        })
    };
    let on_green = || {
        let a = (salt % 360) as f32 * std::f32::consts::TAU / 360.0;
        let p = flat(d.centre) + Vec2::from_angle(a) * (d.green * 0.3).max(2.0);
        (d.green_place, Spot::new(Vec3::new(p.x, d.centre.y, p.y), (flat(d.centre) - p).normalize_or(Vec2::X).perp(), Task::Talk))
    };
    let found = match g.why {
        Why::Kin => g.host.and_then(|h| door(h.home)),
        Why::Friend => d.tavern.filter(|&t| salt % 2 == 0 && !d.plots[t].seats.is_empty()).map(|t| (d.plots[t].place, d.inside_spot(t, salt as usize % d.plots[t].seats.len(), Task::Sit))),
        Why::Market => (!d.stalls.is_empty()).then(|| {
            let p = d.stalls[salt as usize % d.stalls.len()];
            (p, day::around(d, p, 6 + (salt as usize / 7) % 4, Task::Talk))
        }),
        Why::Errand => (0..d.plots.len()).find(|&i| matches!(d.plots[i].purpose, Purpose::Smithy | Purpose::Sawmill | Purpose::Granary)).and_then(door),
    };
    found.unwrap_or_else(on_green)
}

/// A continent's trips table: being worked out, or ready.
enum Table {
    Making(JoinHandle<Vec<visits::Abroad>>),
    Ready(Arc<Vec<visits::Abroad>>),
}

/// The trips about the player: each continent's roads and trips, which settlements are
/// wanted for their people on the roads near the player, and the walks of those at the
/// other end of theirs.
#[derive(Default)]
pub struct Trips {
    tables: HashMap<(i32, i32), Table>,
    /// The settlements wanted for their walkers, as last looked for.
    keep: Vec<((i32, i32), usize)>,
    /// The walk of each at the other end, from its green to where they go there, by who
    /// and which day.
    walks: HashMap<(Who, i64), Walk>,
}

impl Trips {
    /// The settlements of the continent `at` is on whose people walk near `at` on `day`,
    /// on the roads or at the other end: each with its continent, to be made as those
    /// near are. Waiting for the continent and its roads if `wait`, for a screenshot.
    pub fn wanted(&mut self, world: &GameWorld, at: DVec3, day: i64, wait: bool) -> Vec<((i32, i32), usize, Arc<Continent>)> {
        let cell = cell_of(at.x.floor() as i32, at.z.floor() as i32);
        let c = if wait { Some(world.continent(cell.0, cell.1)) } else { world.continent_if_ready(cell.0, cell.1) };
        let Some(c) = c else { return Vec::new() };
        if wait && !matches!(self.tables.get(&cell), Some(Table::Ready(_))) {
            self.tables.insert(cell, Table::Ready(Arc::new(visits::all(&c.trails))));
        }
        if !self.tables.contains_key(&cell) {
            let made = c.clone();
            self.tables.insert(cell, Table::Making(std::thread::spawn(move || visits::all(&made.trails))));
        }
        if matches!(self.tables.get(&cell), Some(Table::Making(job)) if job.is_finished())
            && let Some(Table::Making(job)) = self.tables.remove(&cell)
        {
            match job.join() {
                Ok(t) => {
                    self.tables.insert(cell, Table::Ready(Arc::new(t)));
                }
                Err(_) => log::warn!("the villagers' trips for continent {cell:?} could not be worked out"),
            }
        }
        let Some(Table::Ready(table)) = self.tables.get(&cell) else { return Vec::new() };
        let local = Vec2::new((at.x - (cell.0 * MACRO_SIZE) as f64) as f32, (at.z - (cell.1 * MACRO_SIZE) as f64) as f32);
        let near_road = m(character::SIGHT + ROAD_NEAR);
        let mut out = Vec::new();
        self.keep.clear();
        for a in table.iter() {
            let near = a.trips(day).iter().chain(&a.homecomings(day)).any(|t| {
                let road = &a.roads[t.road];
                let end = c.trails.settlements.get(t.to).is_some_and(|s| s.at().distance(local) < s.radius + m(super::COME));
                end || road.pts.iter().step_by(6).chain(road.pts.last()).any(|p| Vec2::new(p.x, p.z).distance(local) < near_road)
            });
            if near {
                self.keep.push((cell, a.k));
                out.push((cell, a.k, c.clone()));
            }
        }
        out
    }

    /// Whether settlement `k` of continent `cell` is wanted for its people on the roads.
    pub fn keeps(&self, cell: (i32, i32), k: usize) -> bool {
        self.keep.contains(&(cell, k))
    }

    /// Everyone away from the settlements about at `hour`, as figures, seen from `cam` by
    /// the player standing at `player`, put in `out`: on the road, or at the other end
    /// if its people are about too (if not, it is beyond sight). Whoever has stopped to
    /// talk to the player stands where they stopped, and let go walks back to where their
    /// trip has them by `real` (the clock that runs on through a talk), as in their own
    /// settlement (rejoin.rs).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place(&mut self, near: &[Near], stopped: Option<&Stopped>, player: DVec3, cam: DVec3, hour: f32, real: f32, out: &mut Vec<Figure>) {
        let reach = m(character::SIGHT);
        if self.walks.len() > 256 {
            self.walks.clear();
        }
        for n in near {
            let town = &n.town;
            let eye = (cam - town.origin).as_vec3();
            let feet_at = (player - town.origin).as_vec3();
            for r in &town.residents {
                let Some(g) = n.plans.get(r.n).and_then(|p| p.trip.as_ref()).filter(|g| g.away(hour)) else { continue };
                let Some(road) = town.abroad.out.roads.get(g.road) else { continue };
                let who = Who { cell: town.cell, k: town.k, n: r.n, id: r.id };
                let len = road.length();
                let mut apart = false;
                // Setting off from the green and coming to a stop on the other, turning
                // from the way they faced and to it, as along the lanes (motion.rs), so
                // that nothing jumps where their own day takes them up again.
                let home = greens(town, Task::Stand).0.spot.facing;
                let (feet, facing, task, stride, into) = if hour < g.there || hour >= g.leave {
                    let going = hour < g.there;
                    let (t0, t1) = if going { (g.out, g.there) } else { (g.leave, g.back) };
                    let (t, hours) = ((hour - t0) / (t1 - t0).max(1e-4), t1 - t0);
                    let (s, k) = motion::walked(t, hours, len);
                    let (p, way) = road.at(if going { s } else { len - s });
                    let way = if going { way } else { way + std::f32::consts::PI };
                    let end = near.iter().map(|m| &m.town).find(|d| d.cell == town.cell && d.k == g.to).map_or(way, |d| greens(d, Task::Stand).0.spot.facing);
                    let (from, to) = if going { (home, end) } else { (end, home) };
                    (p, motion::walk_facing(t, hours, from, way, to), None, s / m(super::STEP), k)
                } else {
                    let Some(d) = near.iter().map(|m| &m.town).find(|d| d.cell == town.cell && d.k == g.to) else { continue };
                    // The same place both days of a night away.
                    let set_off = if g.night == Night::Over { n.day - 1 } else { n.day };
                    let salt = hash2(r.person.seed, set_off as i32, 0x7217);
                    let (place, spot) = there_spot(d, g, salt);
                    let walk = self.walks.entry((who, n.day)).or_insert_with(|| {
                        let w = d.origin + spot.at.as_dvec3();
                        log::debug!(target: "game::villagers::trips", "{} of {} is {} at {}, at {} by {:.0},{:.0}", r.person.name, town.name, g.why.word(), d.name, d.place_word(place), w.x, w.z);
                        d.walk((d.green_place, &Spot::new(d.centre, Vec2::X, Task::Stand)), (place, &spot))
                    });
                    let length = walk.length();
                    // Staying the night, they go in at evening and come out in the morning.
                    let (from, until) = (if g.night == Night::Over { UP } else { g.there }, if g.night == Night::Away { NIGHT_IN } else { g.leave });
                    let wi = (length / PACE).min((until - from) * 0.45).max(1e-3);
                    if (g.night == Night::Away && hour >= NIGHT_IN.max(g.there + wi)) || (g.night == Night::Over && hour < UP.min(g.leave - wi)) {
                        continue;
                    }
                    // Indoors there, seen only from near by, through the door and the
                    // windows, by a player not in there with them (#214).
                    apart = spot.inside.is_some() && spot.inside != d.inside(feet_at);
                    let green = greens(d, Task::Stand).0.spot.facing;
                    if g.night != Night::Over && hour < g.there + wi {
                        let t = (hour - g.there) / wi;
                        let (along, k) = motion::walked(t, wi, length);
                        let (p, way) = walk.at(along);
                        (p, motion::walk_facing(t, wi, green, way.y.atan2(way.x), spot.facing), None, along / m(super::STEP), k)
                    } else if g.night != Night::Away && hour >= g.leave - wi {
                        let t = (hour - (g.leave - wi)) / wi;
                        let (along, k) = motion::walked(t, wi, length);
                        let (p, way) = walk.at(length - along);
                        (p, motion::walk_facing(t, wi, spot.facing, (-way).y.atan2(-way.x), green), None, along / m(super::STEP), k)
                    } else {
                        (spot.at, spot.facing, Some(spot.task), 0.0, 1.0)
                    }
                };
                let (feet, facing, task, into) = match stopped.filter(|s| s.who == who) {
                    Some(s) if s.let_go.is_none() => (s.at, s.facing, Some(Task::Talk), 1.0),
                    // Let go (#218): the gap back to the road closes as they walk on, rather
                    // than their being put back on it at once.
                    Some(s) => {
                        let (detour, walking) = (s.at - feet, task.is_none());
                        let k = (real - s.let_go.unwrap_or(real)) / super::rejoin::span(detour, walking);
                        (feet + super::rejoin::offset(detour, k), super::rejoin::facing(detour, s.facing, facing, walking, k), task, into)
                    }
                    None => (feet, facing, task, into),
                };
                if feet.distance(eye) > if apart { m(super::INDOOR_SIGHT) } else { reach } {
                    continue;
                }
                let own = r.person.look.carried;
                let carried = match task {
                    Some(t) => t.carried(own),
                    None => Task::Stand.carried_off(own),
                };
                out.push(Figure { who, feet: town.origin + feet.as_dvec3(), facing, task, stride, carried, stool: false, inside: None, ease: motion::Ease { into, held: Task::Stand.carried_off(own) }, apart });
            }
        }
    }
}

/// Someone a villager has a tie with in another settlement (#217), as the talk would speak
/// of them: what they are to each other, their settlement by its index and name, their
/// household's family name (None where their home stands empty this year), and if their
/// settlement's people are about, who they are and their name.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub tie: Tie,
    pub settlement: usize,
    pub town: String,
    pub family: Option<String>,
    pub who: Option<Who>,
    pub name: Option<String>,
}

/// The ties `r` of `town` has in other settlements, nearest settlement first, each the
/// other one and what is known of them (see [`Other`]).
#[allow(dead_code)]
pub fn ties_of<'a>(town: &'a Town, r: &Resident) -> impl Iterator<Item = (Tie, Someone, &'a Other)> + 'a {
    let me = Someone { settlement: town.k, home: r.home, member: r.member };
    let visitor = r.role == Role::Visitor;
    town.abroad.out.ties.iter().zip(&town.abroad.others).filter(move |_| !visitor).filter_map(move |(l, o)| Some((l.tie, l.other(me)?, o)))
}

// For the talk (#218), which builds on this.
#[allow(dead_code)]
impl super::Villagers {
    /// The kin and friends `who` has in other settlements (#217), nearest settlement
    /// first: empty if their settlement's people are not about.
    pub fn ties(&self, who: Who) -> Vec<Known> {
        let Some(near) = self.near.iter().find(|n| n.town.cell == who.cell && n.town.k == who.k) else { return Vec::new() };
        let Some(r) = near.town.residents.get(who.n) else { return Vec::new() };
        ties_of(&near.town, r)
            .map(|(tie, o, other)| {
                let found = self.near.iter().find(|n| n.town.cell == who.cell && n.town.k == o.settlement).and_then(|n| {
                    let them = n.town.residents.iter().find(|q| q.home == o.home && q.member == o.member && q.role != Role::Visitor)?;
                    Some((Who { cell: who.cell, k: o.settlement, n: them.n, id: them.id }, them.person.name.clone()))
                });
                Known { tie, settlement: o.settlement, town: other.town.clone(), family: other.family.clone(), who: found.as_ref().map(|f| f.0), name: found.map(|f| f.1) }
            })
            .collect()
    }

    /// The trip `who` makes today, if they make one (#217): where to, why, and when they
    /// are on the road and there.
    pub fn trip(&self, who: Who) -> Option<&Going> {
        self.near.iter().find(|n| n.town.cell == who.cell && n.town.k == who.k)?.plans.get(who.n)?.trip.as_ref()
    }

    /// Who of the settlements about is in settlement `k` of continent `cell` today from
    /// another, on a trip (#217), and when: for the talk to speak of visitors.
    pub fn visiting(&self, cell: (i32, i32), k: usize) -> Vec<(Who, &Going)> {
        let mut out = Vec::new();
        for n in self.near.iter().filter(|n| n.town.cell == cell) {
            for r in &n.town.residents {
                if let Some(g) = n.plans.get(r.n).and_then(|p| p.trip.as_ref()).filter(|g| g.to == k) {
                    out.push((Who { cell, k: n.town.k, n: r.n, id: r.id }, g));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
