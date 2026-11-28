//! Villagers going to their neighbours (#217): to the next settlement's market with goods,
//! on an errand, or to see kin and friends there, along the trails between, and home again
//! before dark. Most neighbours are more than a morning's walk apart, so most trips are of
//! two days: there by evening, a night under their host's roof, and home the next
//! afternoon.
//!
//! Like the travellers (`super::travel`), nothing here is simulated or saved. Who has kin
//! or a friend where follows from the two settlements alone ([`ties_between`]), and who
//! goes where on a day from the settlement, its roads and the day ([`Abroad::trips`]), so
//! that the same people make the same trips every time. The game turns a trip into a
//! change to that person's day (`villagers::trips`), and draws them on the road and at the
//! other end.
//!
//! Who someone is is the game's to make, from the settlement as it is laid out; here they
//! are only a home and a place in its household ([`Someone`]), which is how the game knows
//! its people too (`Resident::home` and `member`).

use glam::Vec3;

use super::{
    Kind, calendar,
    layout::Purpose,
    quay::along_line,
    travel::{self, Way, Ways},
};
use crate::{
    noise::{hash2, unit},
    scale::m,
    trails::Network,
};

/// How fast the villagers walk, in voxels an hour of the world's day, as `villagers::day`
/// has it: a steady walk of 1.3 m a second at the default length of day.
pub const PACE: f32 = m(130.0);
/// The longest road anyone walks to a neighbour and back in a day, with a while there: a
/// little under five hours each way. Further, they stay the night.
pub const DAY_TRIP: f32 = m(620.0);
/// The longest road anyone walks to a neighbour at all: one they can walk in a day, from
/// the morning to the evening, and home the next day before dusk even in winter.
pub const FURTHEST: f32 = m(1250.0);
/// How far apart, straight across, two settlements may be for their people to have kin or
/// friends in each other: about a long day's walk.
pub const TIE_REACH: f32 = m(2400.0);
/// The days of the week and the day of rest, as the villagers keep them (`villagers::day`).
const WEEK: i64 = 7;
const REST_DAY: i64 = 6;

/// What two people of different settlements are to each other.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tie {
    Kin,
    Friend,
}

impl Tie {
    pub fn word(self) -> &'static str {
        match self {
            Tie::Kin => "kin",
            Tie::Friend => "a friend",
        }
    }
}

/// Someone of a settlement, by their home (its index among the settlement's own plots,
/// `layout.plots`) and which of its household they are.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Someone {
    pub settlement: usize,
    pub home: usize,
    pub member: usize,
}

/// A tie between two people of different settlements. It holds both ways: `b` is to `a`
/// what `a` is to `b`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Link {
    pub tie: Tie,
    pub a: Someone,
    pub b: Someone,
}

impl Link {
    /// The other one of the two, if `of` is one of them.
    pub fn other(&self, of: Someone) -> Option<Someone> {
        if self.a == of {
            Some(self.b)
        } else if self.b == of {
            Some(self.a)
        } else {
            None
        }
    }
}

/// The homes of settlement `k` and how many sleep in each, by index among its own plots.
fn homes(net: &Network, k: usize) -> Vec<(usize, u8)> {
    let Some(layout) = net.layouts.get(k) else { return Vec::new() };
    net.plots[layout.plots.clone()].iter().enumerate().filter(|(_, p)| p.purpose == Purpose::Home && p.sleepers > 0).map(|(i, p)| (i, p.sleepers)).collect()
}

/// One of the grown-ups of a home where `sleepers` sleep, by a die: the first two of a
/// household are its grown-ups (or an elder and a grown-up), the rest its children.
fn grown(sleepers: u8, u: u32) -> usize {
    if sleepers >= 2 { (u & 1) as usize } else { 0 }
}

/// The kin and friends the people of settlements `a` and `b` have in each other: none if
/// they are the same, or further apart than [`TIE_REACH`]; more the nearer they are and the
/// more homes the smaller of them has. The same whichever way round they are asked for,
/// and nobody has more than one tie to the other settlement.
pub fn ties_between(net: &Network, a: usize, b: usize) -> Vec<Link> {
    let (a, b) = (a.min(b), a.max(b));
    let (Some(sa), Some(sb)) = (net.settlements.get(a), net.settlements.get(b)) else { return Vec::new() };
    let far = sa.at().distance(sb.at());
    if a == b || far > TIE_REACH {
        return Vec::new();
    }
    let (ha, hb) = (homes(net, a), homes(net, b));
    if ha.is_empty() || hb.is_empty() {
        return Vec::new();
    }
    let seed = hash2(sa.seed ^ 0x7217_0b1d, sb.seed as i32, 0x71e5);
    let close = 1.0 - far / TIE_REACH;
    let want = ((ha.len().min(hb.len()) as f32 * (0.06 + 0.3 * close)).round() as usize).clamp(1, 8);
    let mut out: Vec<Link> = Vec::new();
    for t in 0..want as i32 * 3 {
        if out.len() >= want {
            break;
        }
        let h = |n: i32| hash2(seed, t, n);
        let (ia, ib) = (ha[h(1) as usize % ha.len()], hb[h(2) as usize % hb.len()]);
        let one = Someone { settlement: a, home: ia.0, member: grown(ia.1, h(3)) };
        let two = Someone { settlement: b, home: ib.0, member: grown(ib.1, h(4)) };
        if out.iter().any(|l| l.a == one || l.b == two) {
            continue;
        }
        let tie = if unit(h(5)) < 0.6 { Tie::Kin } else { Tie::Friend };
        out.push(Link { tie, a: one, b: two });
    }
    out
}

/// Every tie the people of settlement `k` have in other settlements, the nearest
/// settlement's first.
pub fn ties_of(net: &Network, k: usize) -> Vec<Link> {
    let Some(s) = net.settlements.get(k) else { return Vec::new() };
    let mut near: Vec<(usize, f32)> = (0..net.settlements.len()).filter(|&j| j != k).map(|j| (j, net.settlements[j].at().distance(s.at()))).filter(|(_, d)| *d <= TIE_REACH).collect();
    near.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
    near.into_iter().flat_map(|(j, _)| ties_between(net, k, j)).collect()
}

/// A road from a settlement to a neighbour near enough to walk to and back in a day: the
/// way along the trails from the middle of its green to the middle of theirs, and the
/// ground underfoot along it (as `travel::trodden` has it), with how far along each point is.
#[derive(Clone, Debug)]
pub struct Road {
    pub to: usize,
    pub way: Way,
    pub pts: Vec<Vec3>,
    pub along: Vec<f32>,
}

impl Road {
    pub fn length(&self) -> f32 {
        self.along.last().copied().unwrap_or(0.0)
    }

    /// The feet `s` along it from home, and the way it runs there (a camera's yaw).
    pub fn at(&self, s: f32) -> (Vec3, f32) {
        along_line(&self.pts, &self.along, s)
    }
}

/// What a neighbour a road goes to keeps: its kind and seed, for its market days, whether
/// it has stalls, and whether it has a smithy or a mill to take things to.
#[derive(Clone, Copy, Debug)]
pub struct End {
    pub kind: Kind,
    pub seed: u32,
    pub market: bool,
    pub works: bool,
}

/// Why someone goes to a neighbour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Why {
    /// To see their kin, at their house.
    Kin,
    /// To meet a friend, on the green or at the tavern.
    Friend,
    /// To its market, with goods to sell and a list of things to buy.
    Market,
    /// Carrying something to its smithy or mill, or a message.
    Errand,
}

impl Why {
    /// Whether it is work rather than leisure.
    pub fn work(self) -> bool {
        matches!(self, Why::Market | Why::Errand)
    }

    /// What someone is about, in a few words: "going to see kin".
    pub fn word(self) -> &'static str {
        match self {
            Why::Kin => "to see kin",
            Why::Friend => "to see a friend",
            Why::Market => "to market",
            Why::Errand => "on an errand",
        }
    }
}

/// Someone's trip to a neighbour on a day, as it is planned: who, along which of their
/// settlement's roads (by index in [`Abroad::roads`]) to which settlement and why, whom
/// they go to see there, about when they set off from home, and how long they mean to
/// stay there, in hours; whether they stay the night, and if so about when they set off
/// home the next morning. The game fits it into their day, or lets it go if it cannot.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Trip {
    pub who: Someone,
    pub road: usize,
    pub to: usize,
    pub why: Why,
    pub host: Option<Someone>,
    pub set_off: f32,
    pub stay: f32,
    pub overnight: bool,
    pub homeward: f32,
}

/// What a settlement's people have to do with their neighbours: the roads to those near
/// enough to walk to and back in a day, the ties they have in any settlement near, and what
/// is needed to say who goes where on a day, without the rest of the continent.
#[derive(Clone, Debug, Default)]
pub struct Abroad {
    pub k: usize,
    seed: u32,
    homes: Vec<(usize, u8)>,
    pub roads: Vec<Road>,
    pub ends: Vec<End>,
    pub ties: Vec<Link>,
}

impl Abroad {
    /// Settlement `k`'s, the trails as a graph in `ways`.
    pub fn of(net: &Network, ways: &Ways, k: usize) -> Abroad {
        let Some(s) = net.settlements.get(k) else { return Abroad::default() };
        let mut roads = Vec::new();
        let mut ends = Vec::new();
        for (to, way) in ways.from(net, k, FURTHEST) {
            let Some(t) = net.settlements.get(to) else { continue };
            // Not to a settlement with nobody in it.
            if net.layouts.get(to).is_none() || homes(net, to).is_empty() {
                continue;
            }
            let (pts, along) = travel::trodden(net, &way, 0.0, way.length(), s.y as f32);
            let plots = &net.plots[net.layouts[to].plots.clone()];
            let works = plots.iter().any(|p| matches!(p.purpose, Purpose::Smithy | Purpose::Sawmill | Purpose::Granary));
            ends.push(End { kind: t.kind, seed: t.seed, market: !net.layouts[to].market.is_empty(), works });
            roads.push(Road { to, way, pts, along });
        }
        Abroad { k, seed: s.seed, homes: homes(net, k), roads, ends, ties: ties_of(net, k) }
    }

    /// Whom of a neighbour's `who` has a tie with, and what.
    pub fn ties_with(&self, who: Someone) -> impl Iterator<Item = (Tie, Someone)> + '_ {
        self.ties.iter().filter_map(move |l| Some((l.tie, l.other(who)?)))
    }

    /// Who of the settlement sets off to a neighbour on `day` (from the world's first),
    /// and why: now and then to see kin or a friend in a settlement a road goes to, more
    /// on the day of rest; to a neighbour's market on its market day; and on an errand,
    /// most days. Nobody sets off on more than one trip a day, nor while they are away on
    /// one set off the day before. The same for the same day every time.
    pub fn trips(&self, day: i64) -> Vec<Trip> {
        let before = self.wanted(day - 1);
        let mut out = self.wanted(day);
        out.retain(|t| !before.iter().any(|b| b.overnight && b.who == t.who));
        out
    }

    /// Those of the settlement coming home on `day` from a night away: the trips of the
    /// day before that stayed the night.
    pub fn homecomings(&self, day: i64) -> Vec<Trip> {
        self.trips(day - 1).into_iter().filter(|t| t.overnight).collect()
    }

    /// The trips wanted on `day`, before those still away from the day before are left
    /// out.
    fn wanted(&self, day: i64) -> Vec<Trip> {
        let mut out: Vec<Trip> = Vec::new();
        if self.roads.is_empty() || self.homes.is_empty() {
            return out;
        }
        let seed = self.seed ^ (day as u32).wrapping_mul(0x2c1b_3c6d) ^ ((day >> 32) as u32) ^ 0x7217;
        let d = |a: i32, b: i32| unit(hash2(seed, a, b));
        let rest = day.rem_euclid(WEEK) == REST_DAY;
        let most = 2 + self.homes.len() / 6;
        let road_to = |to: usize| self.roads.iter().position(|r| r.to == to);
        let push =|out: &mut Vec<Trip>, t: Trip| {
            if out.len() < most && !out.iter().any(|o| o.who == t.who) {
                out.push(t);
            }
        };
        // To see kin and friends, in a settlement near enough to be there and back.
        for (n, l) in self.ties.iter().enumerate() {
            let (me, them) = if l.a.settlement == self.k { (l.a, l.b) } else { (l.b, l.a) };
            let Some(road) = road_to(them.settlement) else { continue };
            let chance = if rest { 0.16 } else { 0.045 };
            if d(n as i32, 1) >= chance {
                continue;
            }
            let why = if l.tie == Tie::Kin { Why::Kin } else { Why::Friend };
            let set_off = if rest { 8.8 + 1.6 * d(n as i32, 2) } else { 9.2 + 2.2 * d(n as i32, 2) };
            let stay = if why == Why::Kin { 2.0 + 2.0 * d(n as i32, 3) } else { 1.5 + 1.5 * d(n as i32, 3) };
            push(&mut out, Trip { who: me, road, to: them.settlement, why, host: Some(them), set_off, stay, overnight: false, homeward: 0.0 });
        }
        // To a neighbour's market on its market day, with goods: a household or two.
        for (r, end) in self.ends.iter().enumerate() {
            if !end.market || !calendar::is_market_day_of(end.kind, end.seed, day) {
                continue;
            }
            let goers = 1 + (self.homes.len() / 10).min(2);
            for g in 0..goers as i32 {
                if d(100 + r as i32, g * 4) >= 0.75 {
                    continue;
                }
                let home = self.homes[hash2(seed, r as i32, 200 + g) as usize % self.homes.len()];
                let who = Someone { settlement: self.k, home: home.0, member: grown(home.1, hash2(seed, r as i32, 300 + g)) };
                let set_off = 6.9 + 0.9 * d(100 + r as i32, g * 4 + 1);
                push(&mut out, Trip { who, road: r, to: self.roads[r].to, why: Why::Market, host: None, set_off, stay: 2.0 + 1.5 * d(100 + r as i32, g * 4 + 2), overnight: false, homeward: 0.0 });
            }
        }
        // An errand to a neighbour, most working days.
        if !rest && d(400, 0) < 0.65 {
            let r = hash2(seed, 401, 0) as usize % self.roads.len();
            let home = self.homes[hash2(seed, 402, 0) as usize % self.homes.len()];
            let who = Someone { settlement: self.k, home: home.0, member: grown(home.1, hash2(seed, 403, 0)) };
            let set_off = 8.0 + 2.6 * d(404, 0);
            push(&mut out, Trip { who, road: r, to: self.roads[r].to, why: Why::Errand, host: None, set_off, stay: 0.7 + 0.8 * d(405, 0), overnight: false, homeward: 0.0 });
        }
        // Too far to be there and back in a day with a while there, they stay the night,
        // and set off home after breakfast: early from further off.
        for (n, t) in out.iter_mut().enumerate() {
            let hours = self.roads[t.road].length() / PACE;
            t.overnight = self.roads[t.road].length() > DAY_TRIP;
            if t.overnight {
                t.set_off = t.set_off.min(7.2 + 1.2 * d(500 + n as i32, 0));
                t.homeward = (6.6 + 1.4 * d(500 + n as i32, 1)).min(16.6 - hours).max(5.2);
            }
        }
        out
    }
}

/// Every settlement's [`Abroad`] on a continent, in the order of `Network::settlements`:
/// what says, without making any settlement's people, whose trips come near a place.
pub fn all(net: &Network) -> Vec<Abroad> {
    let ways = Ways::of(net);
    (0..net.settlements.len()).map(|k| Abroad::of(net, &ways, k)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{continent::SimConfig, world::GameWorld};

    #[test]
    fn ties_hold_both_ways_and_trips_are_the_same_every_time() {
        let c = GameWorld::with_config(3, SimConfig { size: 256 }).continent(0, 0);
        let net = &c.trails;
        let abroad = all(net);
        let mut ties = 0;
        for (k, a) in abroad.iter().enumerate() {
            for l in &a.ties {
                ties += 1;
                assert_ne!(l.a.settlement, l.b.settlement);
                let (me, them) = if l.a.settlement == k { (l.a, l.b) } else { (l.b, l.a) };
                assert_eq!(me.settlement, k);
                // The other side knows it too, the same tie.
                assert!(abroad[them.settlement].ties.iter().any(|m| m == l), "{k}: a tie {l:?} the other side does not have");
            }
            // Nobody has two ties to one settlement.
            for (i, l) in a.ties.iter().enumerate() {
                for m in &a.ties[i + 1..] {
                    let mine = |x: &Link| if x.a.settlement == k { x.a } else { x.b };
                    let theirs = |x: &Link| if x.a.settlement == k { x.b.settlement } else { x.a.settlement };
                    assert!(!(mine(l) == mine(m) && theirs(l) == theirs(m)), "{k}: two ties to one settlement");
                }
            }
            for day in 280..300 {
                let trips = a.trips(day);
                assert_eq!(trips, a.trips(day));
                for (i, t) in trips.iter().enumerate() {
                    assert_eq!(t.who.settlement, k);
                    assert_eq!(a.roads[t.road].to, t.to);
                    assert!(a.roads[t.road].length() <= FURTHEST + 1.0);
                    assert_eq!(t.overnight, a.roads[t.road].length() > DAY_TRIP);
                    // Not off again while away from the day before.
                    assert!(!a.homecomings(day).iter().any(|h| h.who == t.who), "{k}: off again while away on day {day}");
                    assert!(!trips[i + 1..].iter().any(|o| o.who == t.who), "{k}: someone makes two trips on day {day}");
                }
            }
            // Each road runs from this settlement's green to the other's.
            for r in &a.roads {
                let (s, e) = (r.pts[0], r.pts[r.pts.len() - 1]);
                assert!(glam::vec2(s.x, s.z).distance(net.settlements[k].at()) < 1.0);
                assert!(glam::vec2(e.x, e.z).distance(net.settlements[r.to].at()) < 1.0);
            }
        }
        assert!(ties > 0, "nobody has kin or friends anywhere");
        assert!(abroad.iter().any(|a| !a.roads.is_empty()), "no two settlements near enough to walk between");
        assert!((280..300).any(|d| abroad.iter().any(|a| !a.trips(d).is_empty())), "nobody goes anywhere in twenty days");
    }
}
