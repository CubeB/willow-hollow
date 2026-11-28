//! Walking to the neighbours (#217): the same trips every time, nobody in two places at
//! once, everyone home by dusk, and kin and friends known from both sides.

use std::sync::{Arc, OnceLock};

use glam::{DVec3, Vec2};
use worldgen::{scale::{m, m64}, settlements::visits};

use super::*;
use crate::villagers::{Villagers, day::Now, tests::continent, town::Town};

const YEAR: f32 = crate::season::DEFAULT_YEAR_DAYS;
/// The days looked at: two weeks of summer.
const DAYS: std::ops::Range<i64> = 280..294;

/// A settlement whose people make trips, and those its roads go to, with their people:
/// the one whose people make most trips in the days looked at.
fn towns() -> &'static Vec<Town> {
    static T: OnceLock<Vec<Town>> = OnceLock::new();
    T.get_or_init(|| {
        let c = continent();
        let all = visits::all(&c.trails);
        let k = (0..all.len()).max_by_key(|&k| (DAYS.map(|d| all[k].trips(d).len()).sum::<usize>(), std::cmp::Reverse(k))).expect("a settlement");
        let mut ks = vec![k];
        ks.extend(all[k].roads.iter().map(|r| r.to).take(3));
        ks.into_iter().filter_map(|k| Town::build(c, crate::villagers::tests::SEED, (0, 0), k)).collect()
    })
}

fn date_of(day: i64) -> f32 {
    (day as f32 / YEAR).rem_euclid(1.0)
}

#[test]
fn trips_are_made_and_are_the_same_every_time() {
    let town = &towns()[0];
    let mut made = 0;
    for day in DAYS {
        let (a, b) = (day::plans(town, day, YEAR), day::plans(town, day, YEAR));
        for (p, q) in a.iter().zip(&b) {
            assert_eq!(p.trip, q.trip);
            assert_eq!(p.stays.len(), q.stays.len());
            for (x, y) in p.stays.iter().zip(&q.stays) {
                assert_eq!((x.place, x.arrive, x.leave, x.spot.at), (y.place, y.arrive, y.leave, y.spot.at));
            }
        }
        made += a.iter().filter(|p| p.trip.is_some()).count();
    }
    assert!(made > 0, "{}: nobody went anywhere in a fortnight", town.name);
}

#[test]
fn a_night_away_is_followed_by_the_walk_home() {
    let mut nights = 0;
    for town in towns() {
        for day in DAYS {
            let (today, tomorrow) = (day::plans(town, day, YEAR), day::plans(town, day + 1, YEAR));
            for (p, q) in today.iter().zip(&tomorrow) {
                let Some(g) = p.trip.as_ref().filter(|g| g.night == Night::Away) else { continue };
                let h = q.trip.as_ref().expect("the walk home");
                assert_eq!((h.night, h.to, h.road), (Night::Over, g.to, g.road));
                nights += 1;
            }
            for (p, q) in today.iter().zip(&tomorrow) {
                if q.trip.as_ref().is_some_and(|h| h.night == Night::Over) {
                    assert!(p.trip.as_ref().is_some_and(|g| g.night == Night::Away), "{}: home from a night away not begun", town.name);
                }
            }
        }
    }
    println!("{nights} nights away");
}

#[test]
fn a_trip_keeps_the_day_in_order_and_has_them_home_by_dusk() {
    for town in towns() {
        for day in DAYS {
            let dusk = (day::sunset(date_of(day)) - 0.4).min(18.2);
            for (n, plan) in day::plans(town, day, YEAR).iter().enumerate() {
                let Some(g) = &plan.trip else { continue };
                let r = &town.residents[n];
                match g.night {
                    Night::None => assert!(g.out < g.there && g.there + LEAST_THERE <= g.leave + 1e-4 && g.leave < g.back, "{}: {g:?}", town.name),
                    Night::Away => assert!(g.out < g.there && g.there < 21.0 && g.back >= 24.0, "{}: {g:?}", town.name),
                    Night::Over => assert!(g.out == 0.0 && g.leave < g.back && g.back < 24.0, "{}: {g:?}", town.name),
                }
                // The stays follow one from another.
                for w in plan.stays.windows(2) {
                    assert!(w[0].arrive <= w[0].leave + 1e-4 && w[0].leave <= w[1].arrive + 1e-4, "{}: {} out of order: {:?}", town.name, r.person.name, plan.stays);
                }
                // Away just while the trip has them away, and nowhere else then.
                for k in 0..=240 {
                    let hour = k as f32 * 0.1;
                    let at_away = matches!(plan.now(hour), Now::At(i) if plan.stays[i].spot.inside == Some(AWAY));
                    assert_eq!(at_away, g.away(hour), "{}: {} at {hour}", town.name, r.person.name);
                }
                // Staying the night, abed there; else back home before dusk, and in bed at the
                // end of the day.
                let last = plan.stays.last().unwrap();
                if g.night == Night::Away {
                    assert_eq!((last.spot.task, last.spot.inside), (Task::Lie, Some(AWAY)), "{}: {} not abed away", town.name, r.person.name);
                    continue;
                }
                let home = plan.stays.iter().position(|s| s.arrive >= g.back && s.spot.inside == Some(r.home)).expect("home after");
                assert!(plan.stays[home].arrive <= dusk + 1e-3, "{}: {} home at {} after dusk {dusk}", town.name, r.person.name, plan.stays[home].arrive);
                assert_eq!((last.spot.task, last.spot.inside), (Task::Lie, Some(r.home)), "{}: {} not in bed", town.name, r.person.name);
                assert!(matches!(plan.now(23.5), Now::At(i) if i == plan.stays.len() - 1));
            }
        }
    }
}

/// Everyone of `towns` in sight from `eye` at `hour` of `day`, as drawn.
fn seen_at(towns: &[Town], day: i64, eye: DVec3, hour: f32) -> Vec<Figure> {
    let mut v = Villagers::new();
    v.year_days = YEAR;
    for t in towns {
        v.add(t.clone(), day, 0);
    }
    v.place_all(eye, eye, hour);
    v.seen.clone()
}

#[test]
fn nobody_is_in_two_places_and_walkers_are_seen_on_the_road_and_there() {
    let towns = towns();
    let town = &towns[0];
    let (mut on_road, mut there) = (0, 0);
    for day in DAYS {
        let plans = day::plans(town, day, YEAR);
        for (n, g) in plans.iter().enumerate().filter_map(|(n, p)| Some((n, p.trip.as_ref()?))) {
            let road = &town.abroad.out.roads[g.road];
            let who = |f: &Figure| f.who.k == town.k && f.who.n == n;
            // Halfway along today's walk, from beside the road: seen once, on it.
            let hour = if g.night == Night::Over { (g.leave + g.back) * 0.5 } else { (g.out + g.there) * 0.5 };
            let (p, _) = road.at(road.length() * 0.5);
            let eye = town.origin + (p + glam::Vec3::new(m(3.0), m(1.6), 0.0)).as_dvec3();
            let seen = seen_at(towns, day, eye, hour);
            assert_eq!(seen.iter().filter(|f| who(f)).count(), 1, "{}: {} on the road at {hour}", town.name, town.residents[n].person.name);
            let f = seen.iter().find(|f| who(f)).unwrap();
            assert!(Vec2::new((f.feet.x - eye.x) as f32, (f.feet.z - eye.z) as f32).length() < m(6.0), "not where the road is");
            on_road += 1;
            // While there, from their own green: not at home; and from the other green,
            // seen there once if its people are about.
            let hour = match g.night {
                Night::None => (g.there + g.leave) * 0.5,
                Night::Away => (g.there + NIGHT_IN) * 0.5,
                Night::Over => (UP + g.leave) * 0.5,
            };
            let home = town.origin + town.centre.as_dvec3();
            assert_eq!(seen_at(towns, day, home, hour).iter().filter(|f| who(f)).count(), 0, "{}: {} at home while away", town.name, town.residents[n].person.name);
            if let Some(d) = towns.iter().find(|t| t.k == g.to) {
                let at = d.origin + d.centre.as_dvec3();
                let seen = seen_at(towns, day, at, hour);
                let count = seen.iter().filter(|f| who(f)).count();
                assert!(count <= 1, "{}: {} twice in {}", town.name, town.residents[n].person.name, d.name);
                there += count;
            }
        }
    }
    assert!(on_road > 0, "nobody seen on the road");
    println!("seen on the road {on_road} times, at the other end {there}");
}

#[test]
fn kin_and_friends_are_known_from_both_sides() {
    let towns = towns();
    let mut v = Villagers::new();
    for t in towns {
        v.add(t.clone(), DAYS.start, 0);
    }
    let mut both = 0;
    for t in towns {
        for r in &t.residents {
            let who = Who { cell: t.cell, k: t.k, n: r.n, id: r.id };
            for known in v.ties(who) {
                assert!(!known.town.is_empty());
                let Some(them) = known.who else { continue };
                // They know us back, as the same tie.
                let back = v.ties(them);
                assert!(back.iter().any(|b| b.who == Some(who) && b.tie == known.tie), "{} of {} is {} to {:?} but not back", r.person.name, t.name, known.tie.word(), known.name);
                both += 1;
            }
        }
    }
    assert!(both > 0, "nobody here has kin or friends in the settlements about");
}

/// How many people are in sight of someone standing halfway along roads between
/// settlements, over a fortnight of days (#217): travellers, the settlements' own
/// people about their fields and lanes, and those walking to their neighbours. Run with
/// `VS_SEED=1 cargo test --profile fast -p game trips::tests::measure -- --ignored
/// --nocapture` (`VS_CELL=mx,mz` for another continent than the one of 42186,30679).
#[test]
#[ignore]
fn measure() {
    use worldgen::{macro_layout::cell_of, settlements::travel::{Travel, Ways}, world::GameWorld};
    let seed: u32 = std::env::var("VS_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let cell = std::env::var("VS_CELL").ok().and_then(|s| s.split_once(',').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))).unwrap_or(cell_of(42186, 30679));
    let world = GameWorld::new(seed);
    let c = world.continent(cell.0, cell.1);
    let net = &c.trails;
    let lives = Lives::today(net);
    let travel = Travel::of(&c, seed);
    let ways = Ways::of(net);
    // The roads between neighbours, a few of each length.
    let mut roads: Vec<(usize, usize, worldgen::settlements::travel::Way)> = Vec::new();
    for a in 0..net.settlements.len() {
        for (b, way) in ways.from(net, a, m(2000.0)) {
            if b > a && way.length() > m(250.0) {
                roads.push((a, b, way));
            }
        }
    }
    roads.sort_by(|x, y| x.2.length().total_cmp(&y.2.length()));
    // How far each settlement's nearest neighbour is by trail.
    let mut nearest: Vec<f32> = (0..net.settlements.len()).filter_map(|a| ways.from(net, a, m(6000.0)).first().map(|w| w.1.length() / m(1.0))).collect();
    nearest.sort_by(f32::total_cmp);
    println!("nearest neighbour by trail, metres, of {} settlements: {:?}", nearest.len(), nearest.iter().map(|d| d.round() as i32).collect::<Vec<_>>());
    println!("kinds: {:?}", net.settlements.iter().map(|s| s.kind).collect::<Vec<_>>());
    let step = (roads.len() / 8).max(1);
    let picked: Vec<_> = roads.iter().step_by(step).take(8).collect();
    println!("continent {cell:?}: {} settlements, {} roads between neighbours within 2 km by trail, {} within a day trip", net.settlements.len(), roads.len(), roads.iter().filter(|r| r.2.length() <= visits::DAY_TRIP).count());
    let sight = m(character::SIGHT);
    let mut made: HashMap<usize, Option<Arc<Town>>> = HashMap::new();
    let mut town = |k: usize| made.entry(k).or_insert_with(|| Town::build_in(&c, seed, cell, k, &lives).map(Arc::new)).clone();
    for (a, b, way) in picked {
        let mid = way.at(way.length() * 0.5).0;
        let (ground, _) = worldgen::settlements::travel::trodden(net, way, way.length() * 0.5, way.length() * 0.5, net.settlements[*a].y as f32);
        let (ta, tb) = (town(*a), town(*b));
        let towns: Vec<Town> = [ta, tb].into_iter().flatten().map(|t| (*t).clone()).collect();
        let origin = DVec3::new((cell.0 * MACRO_SIZE) as f64, 0.0, (cell.1 * MACRO_SIZE) as f64);
        let eye = origin + DVec3::new(mid.x as f64, ground[0].y as f64 + m64(1.6), mid.y as f64);
        let (mut trav, mut own, mut walkers, mut hours_any, mut hours) = (0usize, 0usize, 0usize, 0usize, 0usize);
        let mut people = std::collections::HashSet::new();
        for day in 300..314 {
            let plans = travel.near(&c, day, mid, m(300.0));
            let date = date_of(day);
            let mut v = Villagers::new();
            v.year_days = YEAR;
            for t in &towns {
                v.add(t.clone(), day, 0);
            }
            for k in 0..=150 {
                let hour = 6.0 + k as f32 * 0.1;
                hours += 1;
                let t: usize = plans.iter().filter_map(|p| p.at(hour, date, worldgen::settlements::travel::Water::CALM)).map(|s| s.people.iter().filter(|f| Vec2::new(f.feet.x, f.feet.z).distance(mid) < sight).count()).sum();
                v.place_all(eye, eye, hour);
                let (mut o, mut w) = (0, 0);
                for f in v.seen.iter().filter(|f| Vec2::new((f.feet.x - eye.x) as f32, (f.feet.z - eye.z) as f32).length() < sight) {
                    if v.trip(f.who).is_some_and(|g| g.away(hour)) {
                        w += 1;
                        people.insert((f.who.k, f.who.n, day));
                    } else {
                        o += 1;
                    }
                }
                trav += t;
                own += o;
                walkers += w;
                hours_any += (t + o + w > 0) as usize;
            }
        }
        let name = |k: usize| net.names.settlement(k).map_or("?".to_string(), |p| p.name.clone());
        // Each count is of tenths of an hour: a person seen for an hour counts ten.
        println!(
            "{} - {} ({:.0} m by trail), from {:.0},{:.0}: in sight over 14 days of 6:00-21:00, in person-hours: travellers {:.1}, villagers about their own work {:.1}, villagers walking to a neighbour {:.1} ({} trips); someone in sight {:.0}% of the time",
            name(*a),
            name(*b),
            way.length() / m(1.0),
            eye.x,
            eye.z,
            trav as f32 / 10.0,
            own as f32 / 10.0,
            walkers as f32 / 10.0,
            people.len(),
            hours_any as f32 * 100.0 / hours as f32
        );
    }
}

