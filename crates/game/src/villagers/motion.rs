//! How the people of the settlements go from one thing to the next (#204): setting off
//! and coming to a stop, turning to face a new way, putting down what they were at or
//! taking it up, sitting and rising, lying down in bed and getting up. Like the rest of
//! their day, it is worked out from their plan and the clock alone, with nothing kept from
//! one frame to the next: how long it is since they came to a stay, or until they leave
//! it, says how far into what they are doing there they are, and how far along a walk
//! they are says how far into their stride. Every change goes by way of standing at ease,
//! as it was before: the end of a walk is someone stood still, and so is the start of
//! whatever they came to do, so the two meet whatever either is.

use std::collections::HashMap;

use glam::{DVec3, Vec3};
use worldgen::scale::m;

use super::{
    Figure, STEP_SPEED, Who,
    avoid::Routes,
    day::{self, Now, Plan},
    town::{Resident, Spot},
};
use crate::character::{self, Carried, Pose, Task};

/// Seconds to a game hour, at the default length of day: what day.rs walks them at
/// against the pace they are seen to step at.
pub const HOUR: f32 = day::PACE / m(STEP_SPEED);
/// How long it takes, in seconds, to come up to full stride from standing, or down from
/// it to a stop; and to turn to face a new way at either end of a walk.
pub const SET_OFF: f32 = 0.7;
pub const TURN: f32 = 0.8;
/// How long someone takes to go from standing at ease into a pose, or back: at most a
/// third of the time they are there.
pub fn settling(task: Task) -> f32 {
    match task {
        Task::Lie => 3.0,
        Task::Sit | Task::SitLow | Task::Sketch | Task::Milk | Task::Row => 0.9,
        Task::Stand => 0.4,
        _ => 0.6,
    }
}

/// How far someone is into what they are doing, as drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ease {
    /// From 0, standing at ease as they are between one thing and the next, to 1, wholly
    /// at it: their task, or their full stride walking.
    pub into: f32,
    /// What is in their hands as they stand between: what they walk with to it or from it.
    pub held: Carried,
}

impl Ease {
    pub const FULL: Ease = Ease { into: 1.0, held: Carried::None };
}

impl Default for Ease {
    fn default() -> Self {
        Ease::FULL
    }
}

/// Someone as far as how they hold themselves goes: which way they face, what they are
/// at (None walking) and how far into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Being {
    pub facing: f32,
    pub task: Option<Task>,
    pub ease: Ease,
}

/// Eased in and out: 0 below 0, 1 above 1, flat at both ends.
pub fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// `k` of the way round from facing `a` to facing `b`, the shorter way.
pub fn turn_toward(a: f32, b: f32, k: f32) -> f32 {
    let pi = std::f32::consts::PI;
    a + ((b - a + pi).rem_euclid(2.0 * pi) - pi) * k
}

/// How far along a walk `length` voxels long someone is `t` (0 to 1) of the way through the
/// `hours` it takes, and how far into their full stride: they come up to speed over the
/// first [`SET_OFF`] seconds and slow to a stop over the last, a little quicker between
/// so as to be there when the plan has them there. A walk of less than a metre is taken
/// in short steps.
pub fn walked(t: f32, hours: f32, length: f32) -> (f32, f32) {
    let u = t.clamp(0.0, 1.0);
    let secs = hours * HOUR;
    if secs <= 0.0 {
        return (u * length, 1.0);
    }
    let r = (SET_OFF / secs).min(1.0 / 3.0);
    // Speeding up evenly, at speed, slowing evenly: the speed between is `v`.
    let v = 1.0 / (1.0 - r);
    let s = if u < r {
        v * u * u / (2.0 * r)
    } else if u > 1.0 - r {
        1.0 - v * (1.0 - u) * (1.0 - u) / (2.0 * r)
    } else {
        v * (u - r * 0.5)
    };
    let stride = smooth(u.min(1.0 - u) / r) * (length / m(1.0)).min(1.0);
    (s * length, stride)
}

/// Which way someone faces `t` of the way through a walk taking `hours`, going along it
/// `way`: turning from `from`, as they faced where they set off, over the first
/// [`TURN`] seconds, and to `to`, as they will face where they are going, over the last.
pub fn walk_facing(t: f32, hours: f32, from: f32, way: f32, to: f32) -> f32 {
    let secs = (hours * HOUR).max(1e-3);
    let t = t.clamp(0.0, 1.0);
    let f = turn_toward(from, way, smooth(t * secs / TURN));
    turn_toward(f, to, 1.0 - smooth((1.0 - t) * secs / TURN))
}

/// How far from where `spot` has them someone of `build` is drawn `d` voxels along a walk
/// `length` long from it or to it: a seat is come to from before it, where they stand to
/// sit down, and left from there (see [`character::before_seat`]). Over the first metre,
/// or the whole of a shorter walk, so that it is gone at the other end.
pub fn short_of(spot: &Spot, build: &character::Build, d: f32, length: f32) -> Vec3 {
    let before = character::before_seat(spot.task, build, spot.facing, 0.0).as_vec3();
    if before == Vec3::ZERO { before } else { before * (1.0 - smooth(d / m(1.0).min(length).max(1e-3))) }
}

/// How far from where their `i`th stay of `plan` has them sitting someone of `r` is at
/// `hour`, sitting down or getting up: before the seat (see [`short_of`]).
pub fn seat_shift(plan: &Plan, i: usize, hour: f32, r: &Resident) -> Vec3 {
    let Some(s) = plan.stays.get(i) else { return Vec3::ZERO };
    let before = character::before_seat(s.spot.task, &r.person.look.build, s.spot.facing, 0.0);
    if before == DVec3::ZERO {
        return Vec3::ZERO;
    }
    let into = at_stay(plan, i, hour, r.person.look.carried).into;
    character::before_seat(s.spot.task, &r.person.look.build, s.spot.facing, into).as_vec3()
}

/// How far into their `i`th stay of `plan` someone carrying `own` is at `hour`: coming
/// into it from standing after the walk there, or going back to standing before the walk
/// away. Not at the day's ends, where the night goes on into the next day, nor for
/// someone shown at a stay they are still on their way to.
pub fn at_stay(plan: &Plan, i: usize, hour: f32, own: Carried) -> Ease {
    let Some(s) = plan.stays.get(i) else { return Ease::FULL };
    let last = plan.stays.len() - 1;
    let over = settling(s.spot.task).min((s.leave - s.arrive).max(0.0) * HOUR / 3.0);
    let since = if i > 0 && hour >= s.arrive { (hour - s.arrive) * HOUR } else { f32::INFINITY };
    let until = if i < last && hour <= s.leave { (s.leave - hour) * HOUR } else { f32::INFINITY };
    if since.min(until) >= over || over <= 0.0 {
        return Ease::FULL;
    }
    if since <= until {
        Ease { into: smooth(since / over), held: plan.stays[i - 1].spot.task.carried_off(own) }
    } else {
        Ease { into: smooth(until / over), held: s.spot.task.carried_off(own) }
    }
}

/// How `n`, someone of a settlement carrying `own` and drawn `facing` at `task` (None
/// walking) at `hour` by their `plan`, is: turning at the ends of a walk, setting off,
/// stopping, coming into a task and going out of it.
pub fn being(plan: &Plan, routes: &Routes, n: usize, hour: f32, own: Carried, facing: f32, task: Option<Task>) -> Being {
    let ease = match (plan.now(hour), task) {
        (Now::At(i), Some(_)) => at_stay(plan, i, hour, own),
        (Now::Walking(i, t), None) => {
            let (a, b) = (&plan.stays[i], &plan.stays[i + 1]);
            let hours = b.arrive - a.leave;
            let length = routes.get(&(n, i)).map_or(0.0, |r| r.walk.length());
            let facing = walk_facing(t, hours, a.spot.facing, facing, b.spot.facing);
            let held = a.spot.task.carried_off(own);
            return Being { facing, task, ease: Ease { into: walked(t, hours, length).1, held } };
        }
        // Shown at a stay they are still on their way to, too far off to be seen walking.
        _ => Ease::FULL,
    };
    Being { facing, task, ease }
}

/// How long the first half of a change takes, from what someone was at to standing, and
/// the second, from standing to what they come to, in seconds.
const PUT_DOWN: f32 = 0.45;
const TAKE_UP: f32 = 0.5;
/// How long a whole change takes, in seconds.
pub const CHANGE: f32 = PUT_DOWN + TAKE_UP;

/// Someone `t` seconds into a change from being as `from` to being as `to`, made by way
/// of standing at ease: what they were at eases out, then what they come to eases in, as
/// they turn round to face the new way. For someone stopped to talk to the player and for
/// their going back to what they were at after, and for any other change that is not in
/// their plan.
pub fn change(t: f32, from: Being, to: Being) -> Being {
    let facing = turn_toward(from.facing, to.facing, smooth(t / (PUT_DOWN + TAKE_UP)));
    if from.task == to.task {
        // Kept at it, only turning: someone talking from their seat.
        let into = from.ease.into + (to.ease.into - from.ease.into) * smooth(t / (PUT_DOWN + TAKE_UP));
        return Being { facing, task: to.task, ease: Ease { into, held: to.ease.held } };
    }
    if t < PUT_DOWN {
        let into = from.ease.into * (1.0 - smooth(t / PUT_DOWN));
        Being { facing, task: from.task, ease: Ease { into, held: from.ease.held } }
    } else {
        let into = to.ease.into * smooth((t - PUT_DOWN) / TAKE_UP);
        // Stood between, they have what they had as they stood down.
        Being { facing, task: to.task, ease: Ease { into, held: from.ease.held } }
    }
}

/// How someone being as `was` talks to the player, turned `toward` them: stood, or from
/// where they sit, turned on their seat.
pub fn talking(was: Being, toward: f32) -> Being {
    match was.task {
        Some(Task::Sit | Task::SitLow | Task::Sketch | Task::Milk | Task::Row) => Being { facing: toward, ..was },
        _ => Being { facing: toward, task: Some(Task::Talk), ease: Ease::FULL },
    }
}

/// Where the feet of `f`, someone of `r`, are drawn at `clock` seconds, and the pose they
/// are drawn in, with what they carry already in it (see [`character::draw_posed`]).
pub fn posed(r: &Resident, f: &Figure, clock: f32, phase: f32) -> (DVec3, Pose) {
    let build = &r.person.look.build;
    let own = own_pose(r, f, clock, phase);
    let stood = || {
        let p = held_arms(r, f.ease.held, character::task_pose(Task::Stand, build, clock, phase), clock, phase);
        character::carrying(f.ease.held, None, &p)
    };
    if f.task == Some(Task::Lie) {
        if f.ease.into >= 1.0 {
            return (f.feet, own);
        }
        return character::into_bed(build, f.feet, f.facing, f.ease.into, &stood(), &own);
    }
    let mine = character::carrying(f.carried, f.task, &own);
    if f.ease.into >= 1.0 {
        return (f.feet, character::planted(&mine));
    }
    (f.feet, character::planted(&stood().toward(&mine, f.ease.into)))
}

/// How far the hem of what each of those drawn whole wears lags their turning (#214): the
/// one thing about how they are drawn that is kept from one frame to the next, as a
/// swing that follows a turn cannot be told from the moment alone. Each hem hangs on its
/// spring from the way they face (see [`character::swung`]).
#[derive(Default)]
pub struct Hems {
    /// By who: the hem's facing and how fast it turns, and when it was last drawn.
    at: HashMap<Who, ((f32, f32), f32)>,
}

impl Hems {
    /// How far the hem of `who`, drawn facing `facing` at `now` seconds, lags them (see
    /// [`Pose::cloth`]). Someone not drawn a moment ago starts with it hanging still.
    pub fn lag(&mut self, who: Who, facing: f32, now: f32) -> f32 {
        let e = self.at.entry(who).or_insert(((facing, 0.0), now));
        let dt = now - e.1;
        e.0 = if (0.0..0.5).contains(&dt) { character::swung(e.0, facing, dt) } else { (facing, 0.0) };
        e.1 = now;
        character::lagging(e.0.0, facing)
    }

    /// Lets go of those not drawn for a while.
    pub fn forget(&mut self, now: f32) {
        if self.at.len() > 2 * super::MOST_NEAR {
            self.at.retain(|_, e| (0.0..1.0).contains(&(now - e.1)));
        }
    }
}

/// The pose `f`'s task or walk has them in, before what they carry is put in it.
fn own_pose(r: &Resident, f: &Figure, clock: f32, phase: f32) -> Pose {
    let build = &r.person.look.build;
    match f.task {
        Some(t) => character::task_pose(t, build, clock, phase),
        None => {
            let mut g = character::Gait::new(f.facing);
            g.update(character::Doing::Afoot(STEP_SPEED), f.stride, None, false, None, 0.0, 0.0);
            held_arms(r, f.carried, g.pose(), clock, phase)
        }
    }
}

/// A load held in both arms keeps them still before the chest, walking or stood.
fn held_arms(r: &Resident, carried: Carried, mut pose: Pose, clock: f32, phase: f32) -> Pose {
    let held = match carried {
        Carried::Load => Some(Task::Carry),
        Carried::Sheaf => Some(Task::Sheaves),
        Carried::Block => Some(Task::Stone),
        _ => None,
    };
    if let Some(t) = held {
        let held = character::task_pose(t, &r.person.look.build, clock, phase);
        (pose.arm, pose.fore) = (held.arm, held.fore);
    }
    pose
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use glam::DVec3;
    use worldgen::{
        continent::{Continent, SimConfig},
        world::GameWorld,
    };

    use super::*;
    use crate::villagers::{Villagers, town::Town};

    const SEED: u32 = 3;
    /// A day that is not the day of rest.
    const WORKDAY: i64 = 7 * 40 + 1;

    fn continent() -> &'static std::sync::Arc<Continent> {
        static C: OnceLock<std::sync::Arc<Continent>> = OnceLock::new();
        C.get_or_init(|| GameWorld::with_config(SEED, SimConfig { size: 256 }).continent(0, 0))
    }

    /// Everything a figure is drawn by that should not jump: its joints, how high it is
    /// raised and laid back, which way it faces, and where its feet are drawn.
    fn joints(feet: DVec3, facing: f32, p: &Pose) -> Vec<f32> {
        let mut v = vec![p.leg[0], p.leg[1], p.shin[0], p.shin[1], p.arm[0], p.arm[1], p.fore[0], p.fore[1], p.head, p.lean, p.lie];
        v.extend([p.lift, feet.x as f32, feet.y as f32, feet.z as f32].map(|x| x / m(1.0)));
        v.push(facing);
        v
    }

    fn jump(a: &[f32], b: &[f32]) -> f32 {
        let tau = std::f32::consts::TAU;
        let n = a.len();
        a.iter().zip(b).enumerate().map(|(k, (x, y))| if k == n - 1 { (x - y).rem_euclid(tau).min((y - x).rem_euclid(tau)) } else { (x - y).abs() }).fold(0.0, f32::max)
    }

    /// Someone of the biggest settlement as they are drawn at `hour`, seen from where
    /// they are then.
    fn drawn(v: &mut Villagers, n: usize, hour: f32, at: DVec3) -> Option<(Vec<f32>, Option<Task>)> {
        let mut out = Vec::new();
        v.draw(at, at + DVec3::Y * m(1.6) as f64, hour, &mut out);
        let f = *v.seen().iter().find(|f| f.who.n == n)?;
        let r = v.resident(f.who)?;
        let (feet, pose) = super::super::pose_of(r, &f, 0.0);
        Some((joints(feet, f.facing, &pose), f.task))
    }

    #[test]
    fn nobody_jumps_from_one_thing_to_the_next() {
        let c = continent();
        let net = &c.trails;
        let k = (0..net.settlements.len()).max_by_key(|&k| (net.settlements[k].kind, std::cmp::Reverse(k))).unwrap();
        let town = Town::build(c, SEED, (0, 0), k).unwrap();
        let (origin, people) = (town.origin, town.residents.len());
        let mut v = Villagers::new();
        v.add(town, WORKDAY, 0);
        let (mut checked, mut worst) = (0, (0.0f32, String::new()));
        for n in 0..people {
            let plan = v.near[0].plans[n].clone();
            for (i, s) in plan.stays.iter().enumerate() {
                // Just before and just after they come to each stay and leave it, seen
                // from where they are, a millisecond apart.
                for (hour, at) in [(s.arrive, s.spot.at), (s.leave, s.spot.at)] {
                    // Not at the day's ends.
                    if (i == 0 && hour == s.arrive) || (i == plan.stays.len() - 1 && hour == s.leave) {
                        continue;
                    }
                    let at = origin + at.as_dvec3();
                    let step = 1e-3 / HOUR;
                    let (Some((a, ta)), Some((b, tb))) = (drawn(&mut v, n, hour - step, at), drawn(&mut v, n, hour + step, at)) else { continue };
                    checked += 1;
                    let j = jump(&a, &b);
                    if j > worst.0 {
                        worst = (j, format!("{n} at stay {i} ({:?}) at {hour}: {ta:?} to {tb:?}
{a:?}
{b:?}", s.spot.task));
                    }
                }
            }
        }
        println!("{checked} changes looked at; the most anything moved in a millisecond: {} ({})", worst.0, worst.1);
        assert!(checked > people, "only {checked} changes seen");
        assert!(worst.0 < 0.03, "{}: {}", worst.0, worst.1);
    }

    #[test]
    fn a_talk_starts_and_ends_without_a_jump() {
        // Greeted, held for a talk, let go and walked back onto their day (rejoin.rs):
        // looked at every hundredth of a second, nobody jumps.
        let c = continent();
        let net = &c.trails;
        let k = (0..net.settlements.len()).max_by_key(|&k| (net.settlements[k].kind, std::cmp::Reverse(k))).unwrap();
        let town = Town::build(c, SEED, (0, 0), k).unwrap();
        let (origin, centre) = (town.origin, town.centre);
        let mut v = Villagers::new();
        v.add(town, WORKDAY, 0);
        let hour = 10.3;
        let eye = origin + centre.as_dvec3();
        let mut out = Vec::new();
        v.draw(eye, eye + DVec3::Y * m(1.6) as f64, hour, &mut out);
        let some: Vec<_> = v.seen().iter().filter(|f| f.task != Some(Task::Lie)).take(8).map(|f| (f.who, f.feet)).collect();
        assert!(some.len() >= 4);
        let mut worst = (0.0f32, String::new());
        for (who, feet) in some {
            // The player a step off, so that they turn to face them.
            let player = feet + DVec3::new(m(1.5) as f64, 0.0, m(0.5) as f64);
            // The day goes on but while the talk window holds it, so that their day has
            // moved them on by the time they are let go.
            let mut hour = hour;
            let mut last = drawn(&mut v, who.n, hour, player).map(|d| d.0);
            v.greet(who, player, 0, hour, 0.3).unwrap();
            for step in 0..2400 {
                if !(300..700).contains(&step) {
                    hour += 0.01 / HOUR;
                }
                if step == 300 {
                    v.talking(Some(who));
                }
                if step == 700 {
                    v.talking(None);
                }
                v.real += 0.01;
                let now = drawn(&mut v, who.n, hour, player).map(|d| d.0);
                if let (Some(a), Some(b)) = (&last, &now) {
                    let j = jump(a, b);
                    if j > worst.0 {
                        worst = (j, format!("{} at step {step}
{a:?}
{b:?}", who.n));
                    }
                }
                last = now;
            }
        }
        println!("the most anything moved in a hundredth of a second of a talk: {} ({})", worst.0, worst.1);
        assert!(worst.0 < 0.12, "{}: {}", worst.0, worst.1);
    }

    #[test]
    fn getting_into_bed_goes_smoothly_from_standing_to_lying() {
        let build = character::Build::standing(1.7, 1.1, 1.0, 0.0);
        let soles = DVec3::new(10.0, 4.0, -3.0);
        let facing = 0.7;
        let stood = character::task_pose(Task::Stand, &build, 0.0, 0.0);
        let lying = character::task_pose(Task::Lie, &build, 0.0, 0.0);
        let at = |u: f32| {
            let (feet, p) = character::into_bed(&build, soles, facing, u, &stood, &lying);
            joints(feet, facing, &p)
        };
        // Stood at the head of the bed at first, as they came to it; abed at last.
        let head = soles - DVec3::new(facing.cos() as f64, 0.0, facing.sin() as f64) * (character::lying_length(&build) * 0.92) as f64;
        assert!(jump(&at(0.0), &joints(head, facing, &stood)) < 0.01, "{:?}
{:?}", at(0.0), joints(head, facing, &stood));
        assert!(jump(&at(1.0), &joints(soles, facing, &lying)) < 1e-3, "{:?}
{:?}", at(1.0), joints(soles, facing, &lying));
        let steps = 3000;
        for k in 0..steps {
            let (u, w) = (k as f32 / steps as f32, (k + 1) as f32 / steps as f32);
            let j = jump(&at(u), &at(w));
            assert!(j < 0.03, "a jump of {j} at {u}: {:?} to {:?}", at(u), at(w));
        }
    }

    #[test]
    fn standing_still_at_a_task_is_as_it_was() {
        // The knees bend to keep a sole out of the ground only part of the way from one
        // pose to another: no task, held, is changed by it, but for sitting on the ground,
        // where the knee drawn up is bent a little more to keep its foot out of it.
        for t in [Task::Stand, Task::Chop, Task::Hoe, Task::Hammer, Task::Fish, Task::Carry, Task::Fetch, Task::Sweep, Task::Sit, Task::Talk, Task::Tend, Task::Row, Task::Sketch, Task::Sow, Task::Feed, Task::Reap, Task::Saw, Task::Milk, Task::Sheaves, Task::Stone] {
            for clock in [0.0, 0.7, 1.9, 3.3] {
                let p = character::task_pose(t, &character::Build::PLAYER, clock, 0.3);
                assert_eq!(character::planted(&p), p, "{t:?}");
            }
        }
        for stride in [0.0, 0.3, 0.5, 1.1] {
            let mut g = character::Gait::new(0.0);
            g.update(character::Doing::Afoot(STEP_SPEED), stride, None, false, None, 0.0, 0.0);
            assert_eq!(character::planted(&g.pose()), g.pose());
        }
    }

    #[test]
    fn a_walk_starts_and_ends_still_and_arrives_on_time() {
        for (hours, length) in [(0.2, m(100.0)), (0.004, m(2.0)), (0.0005, m(0.3)), (0.05, 0.0)] {
            let (a, ga) = walked(0.0, hours, length);
            let (b, gb) = walked(1.0, hours, length);
            assert!(a.abs() < 1e-4 && (b - length).abs() < 1e-3 && ga == 0.0 && gb == 0.0, "{hours} h, {length}: {a} {b} {ga} {gb}");
            // Never going back, never jumping: the steps between moments a little apart
            // are small and forward.
            let mut last = 0.0;
            for k in 1..=1000 {
                let (d, g) = walked(k as f32 / 1000.0, hours, length);
                assert!(d >= last - 1e-4 && d - last <= length * 0.0031 + 1e-4 && (0.0..=1.0).contains(&g), "{hours} h at {k}: {last} to {d}");
                last = d;
            }
        }
        // Well along a long walk they are in full stride.
        assert_eq!(walked(0.5, 0.2, m(100.0)).1, 1.0);
    }

    #[test]
    fn turning_meets_the_way_they_face_at_either_end() {
        let (from, way, to) = (0.3, 2.9, -2.5);
        assert!((walk_facing(0.0, 0.2, from, way, to) - from).abs() < 1e-5);
        let end = walk_facing(1.0, 0.2, from, way, to);
        assert!((turn_toward(end, to, 1.0) - end).abs() < 1e-5 && (end - to).rem_euclid(std::f32::consts::TAU).min((to - end).rem_euclid(std::f32::consts::TAU)) < 1e-4);
        assert!((walk_facing(0.5, 0.2, from, way, to) - way).abs() < 1e-5);
    }

    #[test]
    fn a_change_goes_by_standing_and_meets_both_ends() {
        let from = Being { facing: 1.0, task: None, ease: Ease { into: 0.8, held: Carried::Axe } };
        let to = Being { facing: -2.0, task: Some(Task::Talk), ease: Ease::FULL };
        assert_eq!(change(0.0, from, to), from);
        let end = change(PUT_DOWN + TAKE_UP, from, to);
        let off = (end.facing - to.facing).rem_euclid(std::f32::consts::TAU);
        assert!(end.task == to.task && end.ease.into == 1.0 && off.min(std::f32::consts::TAU - off) < 1e-4, "{end:?}");
        // Either side of the moment stood between, both are stood at ease.
        let (a, b) = (change(PUT_DOWN - 1e-4, from, to), change(PUT_DOWN + 1e-4, from, to));
        assert!(a.ease.into < 1e-3 && b.ease.into < 1e-3 && a.ease.held == b.ease.held);
    }
}
