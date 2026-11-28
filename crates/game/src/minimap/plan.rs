//! The plan of a settlement (#216): clicking a settlement on the large map opens a view
//! of it from overhead, close in and north up, with what each of its buildings is (a
//! home, a smithy, the tavern, the guild house), where its well, its tree, its shrine
//! and its market are, and who has an errand to offer this week, by the house they live
//! in; with a legend down the left and a button back to the map.
//!
//! What it says is what the game already knows of the settlement: its people and the
//! use of each of its buildings (`villagers::town::Town`, made as its people are when
//! the player walks into it), its layout (`worldgen::settlements::layout`), and the
//! requests pinned to its tavern's board this week (`villagers::notices`), each asked by
//! one of its people. The plan is only of a settlement the map shows, one visited or
//! charted, and is made on a thread of its own as the people are.

use glam::{DVec2, Vec2};
use worldgen::{
    continent::Continent,
    macro_layout::MACRO_SIZE,
    settlements::{Kind, Livelihood, calendar, layout::Purpose, special::Guild},
};

use super::{
    Label,
    gpu::{self, Instance},
    names::{self, Name},
};
use crate::villagers::{
    notices::{self, Errand},
    town::{AWAY, Role, Town},
};

/// What a mark on the plan stands for, and what the legend calls it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Use {
    Home,
    Store,
    /// Where a trade is worked: the weaver's, the woodcutter's, the beekeeper's.
    Work,
    Smithy,
    Tavern,
    Sawmill,
    Granary,
    MarketHall,
    GuildHouse,
    Well,
    Tree,
    Shrine,
    Market,
    /// Someone who has an errand to offer, about the house they live in.
    Errand,
}

impl Use {
    pub fn of(p: Purpose) -> Use {
        match p {
            Purpose::Home => Use::Home,
            Purpose::Store => Use::Store,
            Purpose::Workplace(_) => Use::Work,
            Purpose::Smithy => Use::Smithy,
            Purpose::Tavern => Use::Tavern,
            Purpose::Sawmill => Use::Sawmill,
            Purpose::Granary => Use::Granary,
            Purpose::MarketHall => Use::MarketHall,
            Purpose::GuildHouse => Use::GuildHouse,
        }
    }

    /// What the legend calls it.
    pub fn word(self) -> &'static str {
        match self {
            Use::Home => "Home",
            Use::Store => "Store or woodshed",
            Use::Work => "Workshop",
            Use::Smithy => "Smithy",
            Use::Tavern => "Tavern, with beds and the notice board",
            Use::Sawmill => "Sawmill",
            Use::Granary => "Granary",
            Use::MarketHall => "Market hall",
            Use::GuildHouse => "Guild house",
            Use::Well => "Well",
            Use::Tree => "Village tree",
            Use::Shrine => "Shrine",
            Use::Market => "Market stalls",
            Use::Errand => "Has an errand to offer",
        }
    }

    /// How it is marked: the shape, its colour and its size, a share of the plan's.
    fn mark(self) -> (u32, [f32; 4], f32) {
        match self {
            Use::Home => (gpu::HOUSE, [0.86, 0.72, 0.48, 1.0], 1.0),
            Use::Store => (gpu::SQUARE, [0.58, 0.55, 0.50, 1.0], 0.7),
            Use::Work => (gpu::SQUARE, [0.42, 0.70, 0.52, 1.0], 1.0),
            Use::Smithy => (gpu::SQUARE, [0.92, 0.46, 0.22, 1.0], 1.1),
            Use::Tavern => (gpu::SQUARE, [0.84, 0.30, 0.30, 1.0], 1.2),
            Use::Sawmill => (gpu::SQUARE, [0.66, 0.48, 0.30, 1.0], 1.1),
            Use::Granary => (gpu::SQUARE, [0.82, 0.68, 0.32, 1.0], 0.9),
            Use::MarketHall => (gpu::SQUARE, [0.95, 0.80, 0.34, 1.0], 1.2),
            Use::GuildHouse => (gpu::SQUARE, [0.62, 0.46, 0.84, 1.0], 1.2),
            Use::Well => (gpu::CIRCLE, [0.30, 0.60, 0.88, 1.0], 1.0),
            Use::Tree => (gpu::TRIANGLE, [0.36, 0.68, 0.30, 1.0], 1.2),
            Use::Shrine => (gpu::DIAMOND, [0.88, 0.84, 0.70, 1.0], 1.1),
            Use::Market => (gpu::RING, [0.96, 0.82, 0.36, 1.0], 1.3),
            Use::Errand => (gpu::RING, [1.0, 0.84, 0.30, 1.0], 2.0),
        }
    }
}

/// What a workshop's trade is called on the plan.
pub fn trade_word(l: Livelihood) -> &'static str {
    match l {
        Livelihood::Woodcutter | Livelihood::LoggingCamp => "Woodcutter",
        Livelihood::Sawmill => "Sawmill",
        Livelihood::Weaver => "Basket weaver",
        Livelihood::Fletcher => "Fletcher",
        Livelihood::Fisher => "Fishers",
        Livelihood::Port => "Harbour",
        Livelihood::Hunter => "Hunters",
        Livelihood::Apiary => "Beekeeper",
        Livelihood::Quarry => "Mason",
        Livelihood::Forager => "Herb drier",
        Livelihood::Smithy => "Smithy",
    }
}

/// A mark on the plan: what it is, where (world x and z), and its name, if it has one to
/// be written by it.
#[derive(Clone, Debug)]
pub struct Spot {
    pub what: Use,
    pub at: DVec2,
    pub name: Option<String>,
}

/// An errand someone of the settlement has to offer this week.
#[derive(Clone, Debug)]
pub struct Asked {
    pub who: String,
    /// What it is, in a line: "wants five bundles of firewood".
    pub what: String,
    /// The middle of the house they live in, world x and z.
    pub home: Option<DVec2>,
}

/// Everything the plan shows of a settlement.
#[derive(Clone, Debug)]
pub struct Contents {
    pub kind: Kind,
    pub people: usize,
    pub spots: Vec<Spot>,
    /// The errands on its tavern's board this week, None if it has no board.
    pub errands: Option<Vec<Asked>>,
    /// What else is offered there, in lines: what its guild house's guilds do for the
    /// player, and when its market is.
    pub offers: Vec<String>,
}

/// What `errand` asks, in a line after the asker's name.
fn ask_line(errand: &Errand) -> String {
    const COUNTS: [&str; 9] = ["", "one", "two", "three", "four", "five", "six", "seven", "eight"];
    match errand {
        Errand::Gather { what, count } => format!("wants {} {what}", COUNTS.get(*count as usize).copied().unwrap_or("some")),
        Errand::Lost { what, near } => format!("has lost {what} toward {near}"),
        Errand::Carry { what, town, .. } => format!("has {what} to go to {town}"),
    }
}

/// What the plan shows of `town`, on continent `c`, on day `today` (see
/// `villagers::day_number`).
pub fn contents(town: &Town, c: &Continent, today: i64) -> Contents {
    let origin = DVec2::new(town.origin.x, town.origin.z);
    let world = |p: Vec2| origin + p.as_dvec2();
    let middle = |lo: glam::IVec2, hi: glam::IVec2| world((lo + hi + glam::IVec2::ONE).as_vec2() * 0.5);
    let mut spots = Vec::new();
    for b in &town.plots {
        let what = Use::of(b.purpose);
        let name = match b.purpose {
            Purpose::Home | Purpose::Store => None,
            Purpose::Workplace(l) => Some(trade_word(l).to_string()),
            _ => Some(capital(b.purpose.word())),
        };
        spots.push(Spot { what, at: middle(b.lo, b.hi), name });
    }
    let layout = c.trails.layouts.get(town.k);
    for (_, at, _, _) in &town.well_heads {
        spots.push(Spot { what: Use::Well, at: world(Vec2::new(at.x, at.z)), name: Some("Well".into()) });
    }
    if let Some((at, _)) = layout.and_then(|l| l.tree) {
        spots.push(Spot { what: Use::Tree, at: world(at), name: Some("Village tree".into()) });
    }
    if let Some(p) = town.shrine.and_then(|i| town.places.get(i)) {
        // Those at a shrine stand a pace or two before it, facing it.
        let at = Vec2::new(p.at.x, p.at.z) + p.face * worldgen::scale::m(2.0);
        spots.push(Spot { what: Use::Shrine, at: world(at), name: Some("Shrine".into()) });
    }
    if let Some(stalls) = layout.map(|l| &l.stalls).filter(|s| !s.is_empty()) {
        let sum = stalls.iter().fold(Vec2::ZERO, |a, s| a + Vec2::new(s.x as f32 + 0.5, s.z as f32 + 0.5));
        spots.push(Spot { what: Use::Market, at: world(sum / stalls.len() as f32), name: Some("Market".into()) });
    }

    // The errands are pinned to the tavern's board; somewhere with none has no board.
    let board = town.boards.iter().any(|b| town.plots.get(b.0).is_some_and(|p| p.purpose == Purpose::Tavern));
    let errands = board.then(|| {
        notices::for_week(town, notices::week_of(today))
            .into_iter()
            .map(|r| {
                let home = town.residents.get(r.who).map(|p| p.home).filter(|&h| h != AWAY).and_then(|h| town.plots.get(h)).map(|b| middle(b.lo, b.hi));
                Asked { who: r.name.clone(), what: ask_line(&r.errand), home }
            })
            .collect::<Vec<_>>()
    });

    let mut offers = Vec::new();
    if let Some((_, guilds)) = &town.guilds {
        if guilds.contains(&Guild::Wayfarers) {
            offers.push("Guild house: the wayfarers mark your map from their charts".to_string());
        }
        if guilds.contains(&Guild::Masons) {
            offers.push("Guild house: the masons mark the quarries they work".to_string());
        }
        if guilds.contains(&Guild::Merchants) {
            offers.push("Guild house: the merchants know the market days about".to_string());
        }
    }
    if !town.market.is_empty() {
        match (0..60).find(|&n| calendar::is_market_day_of(town.kind, town.seed, today + n)) {
            Some(0) => offers.push("Market on the green today".to_string()),
            Some(1) => offers.push("Market on the green tomorrow".to_string()),
            Some(n) => offers.push(format!("Market on the green in {n} days")),
            None => {}
        }
    }

    Contents {
        kind: town.kind,
        people: town.residents.iter().filter(|r| r.role != Role::Visitor).count(),
        spots,
        errands,
        offers,
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// How the large map was looked at before the plan was opened, to go back to.
#[derive(Clone, Copy, Debug)]
pub struct Before {
    pub look: DVec2,
    pub span: f64,
    pub yaw: f32,
    pub pitch: f32,
}

/// A settlement's plan, open over the large map.
pub struct Plan {
    /// The continent it is on and its index there.
    pub key: (i32, i32),
    pub k: usize,
    pub name: String,
    /// Its middle, world x and z, and how far its buildings reach, before the contents
    /// come in (from its layout).
    pub centre: DVec2,
    pub reach: f64,
    /// What it shows, once its people have been made.
    pub contents: Option<Contents>,
    pub before: Before,
    /// Where the button back to the map was drawn last frame: its corners, in pixels.
    pub button: (Vec2, Vec2),
}

/// The settlement of continent `c` whose green is nearest `at` (world x and z), if any is
/// within `within` voxels: its index there.
pub fn settlement_at(c: &Continent, at: DVec2, within: f64) -> Option<usize> {
    let origin = DVec2::new(c.desc.mx as f64, c.desc.mz as f64) * MACRO_SIZE as f64;
    let local = (at - origin).as_vec2();
    c.trails
        .settlements
        .iter()
        .enumerate()
        .filter(|(k, _)| *k < c.trails.layouts.len())
        .map(|(k, s)| (k, s.at().distance(local)))
        .filter(|(_, d)| (*d as f64) <= within)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k)
}

/// How wide the plan's legend is, in pixels, on a screen `w` wide with sizes scaled `s`.
pub fn legend_width(w: f32, s: f32) -> f32 {
    (330.0 * s).min(w * 0.42)
}

/// Draws the plan's marks, its legend and its button back, `place` giving where a point
/// of the world (x and z) falls on the screen. `screen` is the screen's size, `s` the
/// scale of sizes. Returns the button's corners.
pub fn draw(plan: &Plan, place: &dyn Fn(DVec2) -> Option<(Vec2, bool)>, screen: Vec2, s: f32, out: &mut Vec<Instance>, labels: &mut Vec<Label>) -> (Vec2, Vec2) {
    const INK: [u8; 4] = [250, 248, 240, 255];
    const PALE: [u8; 4] = [214, 210, 200, 235];
    const GOLD: [u8; 4] = [255, 222, 140, 255];
    let left = 16.0 * s;
    let width = legend_width(screen.x, s);
    let mut taken: Vec<(Vec2, Vec2)> = Vec::new();

    // The button back, at the top left.
    let button = (Vec2::new(left, 14.0 * s), Vec2::new(left + 150.0 * s, 44.0 * s));
    let mut b = Instance::new(gpu::BOX | gpu::FREE, ((button.0 + button.1) * 0.5).into(), 0.0, [0.16, 0.19, 0.24, 0.95]);
    b.size = ((button.1 - button.0) * 0.5 + Vec2::splat(3.0)).into();
    out.push(b);
    let text = "\u{2039}  Back to the map";
    labels.push(Label { pos: [(button.0.x + button.1.x) * 0.5, (button.0.y + button.1.y) * 0.5], text: text.into(), size: 14.0 * s, color: INK, left: false, right: false });
    taken.push(button);

    // The legend: its name and kind, a row for each kind of mark there is on it, and the
    // errands and what else is offered.
    let mut rows: Vec<(Option<Use>, String, f32, [u8; 4])> = Vec::new();
    let line = 13.0 * s;
    match &plan.contents {
        None => rows.push((None, "Drawing up the plan\u{2026}".into(), line, PALE)),
        Some(c) => {
            rows.push((None, format!("{} \u{b7} {} people", capital(c.kind.word()), c.people), line, PALE));
            rows.push((None, String::new(), line * 0.5, PALE));
            let order = [
                Use::Home,
                Use::Work,
                Use::Smithy,
                Use::Tavern,
                Use::Sawmill,
                Use::Granary,
                Use::MarketHall,
                Use::GuildHouse,
                Use::Store,
                Use::Well,
                Use::Tree,
                Use::Shrine,
                Use::Market,
            ];
            for what in order {
                let n = c.spots.iter().filter(|p| p.what == what).count();
                if n > 0 {
                    let word = if n > 1 && matches!(what, Use::Home | Use::Work | Use::Store | Use::Well) { format!("{}  \u{d7}{n}", what.word()) } else { what.word().to_string() };
                    rows.push((Some(what), word, line, INK));
                }
            }
            if let Some(errands) = &c.errands {
                rows.push((None, String::new(), line * 0.5, PALE));
                rows.push((None, "Errands on the tavern's board this week".into(), line, GOLD));
                if errands.is_empty() {
                    rows.push((None, "Nothing pinned up this week".into(), 12.0 * s, PALE));
                }
                for e in errands {
                    rows.push((Some(Use::Errand), format!("{} {}", e.who, e.what), 12.0 * s, INK));
                }
            }
            if !c.offers.is_empty() {
                rows.push((None, String::new(), line * 0.5, PALE));
                for o in &c.offers {
                    rows.push((None, o.clone(), 12.0 * s, PALE));
                }
            }
        }
    }
    let top = 56.0 * s;
    let title = 22.0 * s;
    let gap = 1.45;
    let height = 14.0 * s + title * 1.3 + rows.iter().map(|r| r.2 * gap).sum::<f32>() + 10.0 * s;
    let panel = (Vec2::new(left, top), Vec2::new(left + width, top + height));
    let mut p = Instance::new(gpu::BOX | gpu::FREE, ((panel.0 + panel.1) * 0.5).into(), 0.0, [0.075, 0.095, 0.125, 0.86]);
    p.size = ((panel.1 - panel.0) * 0.5 + Vec2::splat(3.0)).into();
    out.push(p);
    taken.push(panel);
    let inner = width - 24.0 * s;
    let fit = |text: &str, size: f32, room: f32| size.min(room / names::width(text, 1.0).max(1.0));
    let mut y = top + 14.0 * s + title * 0.5;
    labels.push(Label { pos: [left + 12.0 * s, y], text: plan.name.clone(), size: fit(&plan.name, title, inner), color: INK, left: true, right: false });
    y += title * 0.8;
    for (what, text, size, color) in rows {
        y += size * gap * 0.5;
        let mut x = left + 12.0 * s;
        if let Some(what) = what {
            let (kind, colour, scale) = what.mark();
            let icon = 6.5 * s * if what == Use::Errand { 0.9 } else { scale.min(1.2) };
            out.push(Instance::new(kind | gpu::FREE, [x + 7.0 * s, y], icon, colour));
            x += 22.0 * s;
        }
        if !text.is_empty() {
            let room = left + width - 12.0 * s - x;
            labels.push(Label { pos: [x, y], text: text.clone(), size: fit(&text, size, room), color, left: true, right: false });
        }
        y += size * gap * 0.5;
    }

    // How to go back, along the foot.
    let foot = [screen.x * 0.5 + width * 0.5, screen.y - 20.0 * s];
    labels.push(Label { pos: foot, text: "Esc or Back to return to the map      M to close".into(), size: 12.0 * s, color: [225, 222, 214, 200], left: false, right: false });
    taken.push((Vec2::new(foot[0] - 200.0 * s, foot[1] - 10.0 * s), Vec2::new(foot[0] + 200.0 * s, foot[1] + 10.0 * s)));

    // The marks on the plan, and the names by them.
    let Some(c) = &plan.contents else { return button };
    let icon = 7.0 * s;
    let mut named: Vec<Name> = Vec::new();
    // The rings about the houses of those with errands go down first, so that each house
    // is drawn over its ring.
    let mut rings = Vec::new();
    let mut marks = Vec::new();
    let clear = |p: Vec2| p.x > panel.1.x + 4.0 * s && p.x < screen.x - 4.0 * s && p.y > 4.0 * s && p.y < screen.y - 4.0 * s;
    for spot in &c.spots {
        let Some((p, _)) = place(spot.at).filter(|(p, _)| clear(*p)) else { continue };
        let (kind, colour, scale) = spot.what.mark();
        marks.push(Instance::new(kind | gpu::FREE, p.into(), icon * scale, colour));
        if let Some(name) = &spot.name {
            let size = 12.5 * s;
            let weight = match spot.what {
                Use::Tavern | Use::GuildHouse | Use::MarketHall | Use::Smithy => 300.0,
                Use::Well | Use::Tree | Use::Shrine | Use::Market => 250.0,
                _ => 200.0,
            };
            let lift = icon * scale + 9.0 * s;
            named.push(Name { text: name.clone(), at: Vec2::new(p.x, p.y + lift), or: Some(Vec2::new(p.x, p.y - lift)), size, weight, color: INK });
        }
    }
    // Who has an errand to offer, by the house they live in: a gold ring about it and
    // their name.
    for e in c.errands.iter().flatten() {
        let Some((p, _)) = e.home.and_then(|h| place(h)).filter(|(p, _)| clear(*p)) else { continue };
        let (kind, colour, scale) = Use::Errand.mark();
        rings.push(Instance::new(kind | gpu::FREE, p.into(), icon * scale, colour));
        let lift = icon * scale + 8.0 * s;
        named.push(Name { text: e.who.clone(), at: Vec2::new(p.x, p.y - lift), or: Some(Vec2::new(p.x, p.y + lift)), size: 13.0 * s, weight: 400.0, color: GOLD });
    }
    out.extend(rings);
    out.extend(marks);
    for n in names::declutter(named, (Vec2::new(panel.1.x, 0.0), screen), &taken, 4.0 * s) {
        labels.push(Label { pos: n.at.into(), text: n.text, size: n.size, color: n.color, left: false, right: false });
    }
    button
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldgen::world::GameWorld;

    /// Every building of every settlement is on its plan with its use, the tavern and
    /// the guild house are named, a well, a tree and a market are where the layout has
    /// them, and whoever has an errand on the board is marked at a house of theirs.
    #[test]
    fn a_plan_shows_every_building_by_its_use_and_who_has_errands() {
        let world = GameWorld::with_config(3, worldgen::continent::SimConfig { size: 256 });
        let c = world.continent(0, 0);
        let lives = world.lives(0, 0, &c);
        let mut kinds = std::collections::HashSet::new();
        let (mut errands, mut boards) = (0, 0);
        for k in 0..c.trails.layouts.len().min(12) {
            let Some(town) = Town::build_in(&c, world.seed(), (0, 0), k, &lives) else { continue };
            let plan = contents(&town, &c, 40);
            let centre = DVec2::new(town.origin.x + town.centre.x as f64, town.origin.z + town.centre.z as f64);
            kinds.insert(town.kind);
            let buildings = plan.spots.iter().filter(|s| !matches!(s.what, Use::Well | Use::Tree | Use::Shrine | Use::Market)).count();
            assert_eq!(buildings, town.plots.len(), "{}", town.name);
            for (b, spot) in town.plots.iter().zip(&plan.spots) {
                assert_eq!(spot.what, Use::of(b.purpose));
                assert!(spot.at.distance(centre) <= town.extent as f64, "{} has a building out of it", town.name);
                if matches!(b.purpose, Purpose::Tavern | Purpose::GuildHouse | Purpose::Smithy) {
                    assert!(spot.name.is_some(), "{} has its {} named", town.name, b.purpose.word());
                }
            }
            assert_eq!(plan.spots.iter().filter(|s| s.what == Use::Well).count(), town.well_heads.len());
            // The errands are on the tavern's board, so only where there is one: never in
            // a hamlet.
            let has_tavern = town.plots.iter().any(|b| b.purpose == Purpose::Tavern);
            assert!(plan.errands.is_none() || has_tavern, "{}", town.name);
            if town.kind == Kind::Hamlet {
                assert!(plan.errands.is_none(), "{}", town.name);
            }
            boards += plan.errands.is_some() as usize;
            for e in plan.errands.iter().flatten() {
                errands += 1;
                assert!(!e.who.is_empty() && !e.what.is_empty());
                let home = e.home.expect("someone of the settlement asks, who lives in it");
                assert!(home.distance(centre) <= town.extent as f64);
            }
            if !town.market.is_empty() {
                assert!(plan.spots.iter().any(|s| s.what == Use::Market));
            }
            // A click on its green finds it again.
            assert_eq!(settlement_at(&c, centre, 10.0), Some(k));
        }
        assert!(kinds.len() >= 2, "{kinds:?}");
        assert!(boards > 0 && errands > 0, "{boards} boards, {errands} errands");
    }

    #[test]
    fn an_errand_reads_as_a_line_after_a_name() {
        assert_eq!(ask_line(&Errand::Gather { what: "bundles of firewood", count: 5 }), "wants five bundles of firewood");
        assert_eq!(ask_line(&Errand::Lost { what: "a brown goat", near: "Hob Tor".into() }), "has lost a brown goat toward Hob Tor");
        assert_eq!(ask_line(&Errand::Carry { what: "a letter", kin: "aunt", to: 3, town: "Wick".into() }), "has a letter to go to Wick");
    }
}
