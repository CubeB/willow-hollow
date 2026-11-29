//! What someone says when the player greets them (#204): a short, kind line from
//! lines.txt, naming the places they know (their own settlement, the next one along, the
//! river, the village tree) and the season.
//!
//! And a conversation with them, the window open and the world's time held: what they
//! are about and since when, where they will be later and when, how long they have lived
//! there, what day it is and how far off the market and the festivals are, and the way to
//! somewhere. Every hour and day they speak of is read from their day's plan (day.rs) and
//! the calendar, so what they say is what the player sees them do.

use glam::{Vec2, Vec3};
use worldgen::{
    biome::Biome,
    continent::Continent,
    features::landmarks::Landmark,
    names::{Place as Named, PlaceKind, folk::Sex},
    noise::hash2,
    scale::m,
    settlements::{
        calendar,
        layout::Purpose,
        visits::{Someone, Tie, Why},
        years::Lives,
    },
};

use super::{
    day::{self, Now, Plan, Stay},
    lanes::flat,
    notices::{self, Errand},
    town::{AWAY, Resident, Role, Town, Where},
    trips::{Going, Night},
};
use crate::character::Task;
use crate::people::{self, Age, Trade};

const LINES: &str = include_str!("lines.txt");

/// The lines of one section of lines.txt.
fn section(name: &str) -> Vec<&'static str> {
    let mut on = false;
    let mut out = Vec::new();
    for line in LINES.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(head) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            on = head == name;
        } else if on {
            out.push(line);
        }
    }
    out
}

/// The season of `date` (0 to 1 from the spring equinox), in a word.
pub fn season(date: f32) -> &'static str {
    ["spring", "summer", "autumn", "winter"][((date.rem_euclid(1.0) * 4.0) as usize).min(3)]
}

/// The part of the day `hour` is in, as it is said in a greeting.
pub fn part_of_day(hour: f32) -> &'static str {
    match hour {
        h if h < 12.0 => "morning",
        h if h < 17.5 => "afternoon",
        _ => "evening",
    }
}

/// What the slots of a greeting are filled with: the place they live, the hour and the
/// season.
fn base(town: &Town, r: &Resident, hour: f32, date: f32, slot: &str) -> Option<String> {
    Some(match slot {
        "town" => town.name.clone(),
        "neighbour" => town.near.clone()?,
        "river" => town.river.clone()?,
        "season" => season(date).into(),
        "hamlet" => town.hamlets.get(r.from?)?.name.clone(),
        "time" => part_of_day(hour).into(),
        "trade" => match r.person.trade {
            Trade::None | Trade::Traveller => return None,
            t => t.word().into(),
        },
        _ => return None,
    })
}

/// Fills the slots of `line` from `look`, or None if it has one there is nothing for.
fn fill_with(line: &str, look: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}')? + open;
        let word = look(&rest[open + 1..close])?;
        // "the {river}" of a river whose name has its own article: "the Nantdur", not
        // "the The Nantdur".
        let word = match word.strip_prefix("The ") {
            Some(bare) if out.to_lowercase().ends_with("the ") => bare.to_string(),
            // And within a sentence, "past the Old Mill", not "past The Old Mill".
            Some(bare) if !out.trim_end().is_empty() && !out.trim_end().ends_with(['.', '!', '?']) => format!("the {bare}"),
            _ => word,
        };
        // And one goes home, not "to home".
        if word.starts_with("home") && out.ends_with(" to ") {
            out.truncate(out.len() - 3);
        }
        // And works in the garden, not "at the garden".
        if word == "the garden" && out.ends_with(" at ") {
            out.truncate(out.len() - 3);
            out.push_str("in ");
        }
        out.push_str(&word);
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    Some(sentences(&capital(&out)))
}

/// `s` with each sentence in it begun with a capital, as a slot filled after a full stop
/// may not be: "...my cousin Jory. About an hour's walk on, I'd say."
fn sentences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut after = false;
    let mut last = ' ';
    for c in s.chars() {
        if after && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            after = false;
        } else {
            if c != ' ' {
                after = false;
            }
            if c == ' ' && matches!(last, '.' | '!' | '?') {
                after = true;
            }
            out.push(c);
        }
        last = c;
    }
    out
}

/// `s` begun with a capital: a line beginning with a slot, or a sentence after another.
fn capital(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Fills the slots of `line`, or None if it has one the place has nothing for.
fn fill(line: &str, town: &Town, r: &Resident, hour: f32, date: f32) -> Option<String> {
    fill_with(line, &|slot| base(town, r, hour, date, slot))
}

/// One of `lines`, picked by `pick`, with its slots filled: the first that can be from
/// there on.
fn one(lines: &[&str], pick: u32, town: &Town, r: &Resident, hour: f32, date: f32) -> Option<String> {
    let n = lines.len();
    (0..n).find_map(|k| fill(lines[(pick as usize + k) % n.max(1)], town, r, hour, date))
}

/// The opening section for `r` met `met` times before.
fn opening_section(r: &Resident, met: u32) -> &'static str {
    match (r.person.age, met) {
        (Age::Child, _) => "open child",
        (_, 0) if r.role == Role::Visitor => "open visitor",
        (_, 0) => "open first",
        (_, 1..=3) => "open again",
        _ => "open often",
    }
}

/// What `r` says on being greeted for the `met`th time (from 0) at `hour` on `date`.
pub fn greeting(town: &Town, r: &Resident, met: u32, hour: f32, date: f32) -> String {
    greeting_said(town, r, met, hour, date).0
}

/// How near the green a named place may be for a greeting to name it: one said from
/// anywhere in the settlement, and so of places far enough off that they lie the same way
/// from all of it.
const GREETING_FROM: f32 = 600.0;

/// What `r` says on being greeted, and the place it names and where, as said from the
/// green.
pub fn greeting_said(town: &Town, r: &Resident, met: u32, hour: f32, date: f32) -> (String, Option<Mention>) {
    let h = |k: i32| hash2(r.person.seed, met as i32, k);
    let open = opening_section(r, met);
    // What they talk of: anyone of the places about, and their own concerns; and most
    // often something of their own, of the country about, their household, their trade
    // and their kin elsewhere (#218), so that no two say the same.
    let mut about: Vec<&'static str> = vec!["remark season", "remark neighbour", "remark river", "remark tree"];
    match r.role {
        Role::Child => about = vec!["remark child", "remark child", "remark tree", "remark neighbour"],
        Role::Elder => about.extend(["remark elder", "remark elder"]),
        Role::Worker | Role::Seller | Role::Innkeeper => about.push("remark trade"),
        Role::Homemaker => {}
        Role::Visitor => about = vec!["remark visitor", "remark visitor", "remark season"],
    }
    let mut facts: Vec<Fact> = about.into_iter().map(|s| Fact::new(s, Vec::new())).collect();
    if r.role != Role::Visitor {
        let far = |f: &Fact| f.named.as_ref().is_none_or(|n| n.metres >= GREETING_FROM);
        let country = country_facts(town, flat(town.centre)).into_iter().filter(far);
        if r.person.age == Age::Child {
            facts.extend(country.map(|f| Fact { section: if f.named.is_some() { "child sight" } else { "child ground" }, ..f }));
        } else {
            facts.extend(country);
        }
        facts.extend(life_facts(town, r, None));
    }
    let look = |f: &Fact, slot: &str| f.slots.iter().find(|s| s.0 == slot).map(|s| s.1.clone()).or_else(|| base(town, r, hour, date, slot));
    let opening = one(&section(open), h(1), town, r, hour, date).unwrap_or_else(|| format!("Welcome to {}.", town.name));
    // A greeting names somewhere: their own settlement, the next, the river, the tree or a
    // place of the country about, and says where or when (the season). One of their own
    // life that names nowhere, such as their household, waits to be asked about.
    let bare = |s: &String| s.trim_start_matches("The ").to_string();
    let mut places: Vec<String> = vec![town.name.clone(), "village tree".into()];
    places.extend(town.near.iter().chain(&town.river).map(bare));
    places.extend(town.neighbours.iter().map(|n| n.name.clone()));
    places.extend(town.lore.sights.iter().map(|s| bare(&s.name)));
    let mut close: Vec<String> = vec![town.name.clone(), "tree".into(), "spring".into(), "summer".into(), "autumn".into(), "winter".into()];
    close.extend(town.near.iter().chain(&town.river).map(bare));
    let names_somewhere = |said: &str| {
        let all = format!("{opening} {said}");
        places.iter().any(|p| all.contains(p.as_str())) && close.iter().any(|p| all.contains(p.as_str()))
    };
    let classic = facts.iter().take_while(|f| f.section.starts_with("remark")).count();
    let start = h(2) as usize % facts.len();
    let remark = (0..facts.len()).find_map(|k| {
        let i = (start + k) % facts.len();
        let f = &facts[i];
        let lines = section(f.section);
        let n = lines.len().max(1);
        (0..lines.len())
            .filter_map(|j| fill_with(lines[(h(3) as usize + j) % n], &|s| look(f, s)))
            .find(|said| i < classic || names_somewhere(said))
            .map(|said| (said.clone(), f.named.clone().map(|n| Mention { line: said, ..n })))
    });
    match remark {
        Some((remark, named)) => (format!("{opening} {remark}"), named),
        None => (opening, None),
    }
}

// What the people of a settlement know of the country about it (#218): the named places
// near, the woods, moors and the sea round about, and the names of their kin and friends
// in the settlements near, worked out once as the settlement is made.

/// How far about their settlement its people speak of the named places, in metres: an
/// afternoon's walk.
const LORE_REACH: f32 = 2500.0;
/// How near the edge of their settlement a stretch of woods or moor has to begin to be
/// spoken of, and where the looking for one begins: beyond its fields.
const GROUND_FROM: [f32; 5] = [450.0, 700.0, 1000.0, 1400.0, 1900.0];

/// A named place of the country about a settlement: what it is called and what kind of
/// place it is, and where, continent-local voxels (its middle, its course if it is a long
/// place such as a river, and how far it reaches about that).
#[derive(Clone, Debug)]
pub struct Sight {
    pub name: String,
    pub kind: PlaceKind,
    pub at: Vec2,
    pub line: Vec<Vec2>,
    pub radius: f32,
}

impl Sight {
    fn of(p: &Named) -> Sight {
        Sight { name: p.name.clone(), kind: p.kind, at: p.at, line: p.line.clone(), radius: p.radius }
    }

    /// The point of it nearest `p`: of its course, or its middle, and from there `radius`
    /// toward `p`.
    pub fn nearest(&self, p: Vec2) -> Vec2 {
        nearest_of(self.at, &self.line, self.radius, p)
    }
}

/// The point nearest `p` of a place at `at` along `line`, reaching `radius` about them.
pub fn nearest_of(at: Vec2, line: &[Vec2], radius: f32, p: Vec2) -> Vec2 {
    let mut best = at;
    for pair in line.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let ab = b - a;
        let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
        let q = a + ab * t;
        if q.distance(p) < best.distance(p) {
            best = q;
        }
    }
    if let [only] = line {
        best = if only.distance(p) < best.distance(p) { *only } else { best };
    }
    let d = best.distance(p);
    if d <= radius { p } else { best + (p - best) / d * radius }
}

/// A stretch of country about a settlement that is not its fields: a wood, the moor, a
/// marsh, the sea; and the first point of it found going out from the green one way,
/// continent-local voxels.
#[derive(Clone, Copy, Debug)]
pub struct Ground {
    pub biome: Biome,
    pub at: Vec2,
}

/// What a stretch of country is called in talk, and the section of lines.txt that speaks
/// of it; None for country nobody would remark on.
pub fn ground_word(b: Biome) -> Option<(&'static str, &'static str)> {
    Some(match b {
        Biome::Taiga => ("the pinewoods", "ground woods"),
        Biome::Deciduous => ("the woods", "ground woods"),
        Biome::OldGrowth => ("the old forest", "ground woods"),
        Biome::Woodland => ("the woodland", "ground woods"),
        Biome::Rainforest => ("the forest", "ground woods"),
        Biome::BirchGrove => ("the birch woods", "ground woods"),
        Biome::SnowyPine => ("the spruce woods", "ground woods"),
        Biome::Moor => ("the moor", "ground moor"),
        Biome::Heath => ("the heath", "ground moor"),
        Biome::Marsh => ("the marshes", "ground wet"),
        Biome::Bog => ("the bog", "ground wet"),
        Biome::Mangrove => ("the mangroves", "ground wet"),
        Biome::Ocean => ("the sea", "ground sea"),
        Biome::DuneSea => ("the dunes", "ground dry"),
        Biome::RedRock => ("the red rocks", "ground dry"),
        _ => return None,
    })
}

/// The biome of `c` at continent-local `p`, or None off its edge.
pub fn biome_at(c: &Continent, p: Vec2) -> Option<Biome> {
    let cell = c.cell_size();
    let (x, z) = ((p.x / cell).floor(), (p.y / cell).floor());
    if x < 0.0 || z < 0.0 || x as usize >= c.size || z as usize >= c.size {
        return None;
    }
    c.biome.get(z as usize * c.size + x as usize).map(|&b| Biome::from_u8(b))
}

/// What a settlement's people know of the country about it.
#[derive(Clone, Debug, Default)]
pub struct Lore {
    /// The named places within [`LORE_REACH`] that are not settlements, nearest first.
    pub sights: Vec<Sight>,
    /// The woods, moors, marshes and the sea about it, each where it is first found going
    /// out from the green, nearest first, one of each kind.
    pub grounds: Vec<Ground>,
    /// The country it is in, by the name of its region.
    pub country: Option<String>,
    /// The name of the one each of its people's ties goes to (`town.abroad.out.ties`), by
    /// who they are: the name their own settlement gives them, worked out without making its
    /// people.
    pub kin: Vec<(Someone, String)>,
}

impl Lore {
    /// What the people of settlement `k` of `c` know, as its homes stand in the year
    /// `lives` is for, `town` made but for this.
    pub fn of(c: &Continent, k: usize, lives: &Lives, town: &Town) -> Lore {
        let net = &c.trails;
        let names = &net.names;
        let at = flat(town.centre);
        let mut near: Vec<(f32, &Named)> = names
            .places
            .iter()
            .filter(|p| p.settlement.is_none() && !matches!(p.kind, PlaceKind::Region | PlaceKind::Range | PlaceKind::Rift | PlaceKind::Fault | PlaceKind::Island))
            .filter(|p| !matches!(p.kind, PlaceKind::Hamlet | PlaceKind::Village | PlaceKind::Town | PlaceKind::GreatTown))
            .map(|p| (p.distance(at), p))
            .filter(|p| p.0 < m(LORE_REACH))
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let sights = near.into_iter().take(14).map(|p| Sight::of(p.1)).collect();
        // Going out from the green eight ways, the first stretch of country of note each
        // way, past the fields; one of each kind, the nearest.
        let mut grounds: Vec<(f32, Ground)> = Vec::new();
        for way in 0..8 {
            let dir = Vec2::from_angle(way as f32 * std::f32::consts::FRAC_PI_4);
            let found = GROUND_FROM.iter().find_map(|&d| {
                let p = at + dir * m(d);
                let b = biome_at(c, p)?;
                ground_word(b).map(|_| (d, Ground { biome: b, at: p }))
            });
            if let Some((d, g)) = found {
                match grounds.iter_mut().find(|h| ground_word(h.1.biome).map(|w| w.0) == ground_word(g.biome).map(|w| w.0)) {
                    Some(h) if h.0 <= d => {}
                    Some(h) => *h = (d, g),
                    None => grounds.push((d, g)),
                }
            }
        }
        grounds.sort_by(|a, b| a.0.total_cmp(&b.0));
        let country = names.places.iter().filter(|p| p.kind == PlaceKind::Region).min_by(|a, b| a.distance(at).total_cmp(&b.distance(at))).filter(|p| p.distance(at) < m(400.0)).map(|p| p.name.clone());
        let kin = town.abroad.out.ties.iter().filter_map(|l| {
            let other = if l.a.settlement == k { l.b } else { l.a };
            Some((other, name_in(c, lives, other)?))
        });
        Lore { sights, grounds: grounds.into_iter().map(|g| g.1).collect(), country, kin: kin.collect() }
    }
}

/// The name of `o` as their own settlement gives it them (`Town::people`), without making
/// its people: a household's names follow from its home's seed, its tongue and how many
/// sleep there, and not from its trade or its wealth. None if nobody lives there this year.
fn name_in(c: &Continent, lives: &Lives, o: Someone) -> Option<String> {
    let net = &c.trails;
    let (s, layout) = (net.settlements.get(o.settlement)?, net.layouts.get(o.settlement)?);
    let plot = layout.plots.start + o.home;
    let p = net.plots.get(plot)?;
    if !lives.standing(plot) || p.sleepers == 0 {
        return None;
    }
    let seed = hash2(s.seed ^ 0x9e09_1e5, o.home as i32, 1);
    let rebuilt = lives.generation(plot);
    let seed = if rebuilt == 0 { seed } else { hash2(seed, rebuilt as i32, 0x5e8a) };
    let household = people::household_of(seed, s.region, net.names.tongue_at(s.at()), 0.5, Trade::None, p.sleepers as usize);
    household.get(o.member).map(|p| p.name.clone())
}

/// Someone's given name, as their own say it.
fn given(name: &str) -> String {
    name.split(' ').next().unwrap_or(name).to_string()
}

/// Someone a villager has a tie with in another settlement (#217), as they speak of them.
#[derive(Clone, Debug)]
pub struct Tied {
    pub tie: Tie,
    /// Who they are, by their settlement and home: for checking the tie from their side.
    #[cfg_attr(not(test), allow(dead_code))]
    pub who: Someone,
    pub settlement: usize,
    pub town: String,
    pub name: String,
    /// How far it is to walk there, in metres, by the road or, with none, roughly.
    pub metres: f32,
}

/// The kin and friends `r` of `town` has in other settlements, nearest first, by name.
pub fn ties(town: &Town, r: &Resident) -> Vec<Tied> {
    super::trips::ties_of(town, r)
        .filter_map(|(tie, o, other)| {
            let name = town.lore.kin.iter().find(|k| k.0 == o)?.1.clone();
            let road = town.abroad.out.roads.iter().find(|w| w.to == o.settlement).map(|w| w.length());
            let crow = town.neighbours.iter().find(|n| n.k == o.settlement).map(|n| n.far * 1.25);
            let metres = road.or(crow)? / m(1.0);
            Some(Tied { tie, who: o, settlement: o.settlement, town: other.town.clone(), name, metres })
        })
        .collect()
}

/// Someone in from another settlement today (#217), as their hosts and the people of the
/// place they are visiting speak of them.
#[derive(Clone, Debug)]
pub struct Guest {
    pub name: String,
    pub from: String,
    pub why: Why,
    /// Whether they have come to see this one.
    pub mine: bool,
    /// Whether they stay the night.
    pub night: bool,
}

/// What a conversation knows of someone's people beyond their own settlement: who is
/// visiting there today.
#[derive(Clone, Debug, Default)]
pub struct Folk {
    pub guests: Vec<Guest>,
}

impl super::Villagers {
    /// Who is in `who`'s settlement from elsewhere at `hour` (`Villagers::visiting`), and
    /// which of them have come to see `who`.
    pub fn folk(&self, who: super::Who, hour: f32) -> Folk {
        let Some(r) = self.resident(who) else { return Folk::default() };
        let me = Someone { settlement: who.k, home: r.home, member: r.member };
        let mut guests = Vec::new();
        for (them, g) in self.visiting(who.cell, who.k) {
            // There now, not on the road.
            let there = match g.night {
                Night::None => (g.there..g.leave).contains(&hour),
                Night::Away => hour >= g.there,
                Night::Over => hour < g.leave,
            };
            let (Some(q), true) = (self.resident(them), there) else { continue };
            let from = self.towns().find(|t| t.cell == them.cell && t.k == them.k).map_or_else(String::new, |t| t.name.clone());
            guests.push(Guest { name: q.person.name.clone(), from, why: g.why, mine: g.host == Some(me), night: g.night != Night::None });
        }
        Folk { guests }
    }
}

/// Who someone's household are to them, by name: the words lines.txt fills its household
/// slots with.
fn household(town: &Town, r: &Resident) -> Vec<(&'static str, String)> {
    let home: Vec<&Resident> = town.residents.iter().filter(|q| q.home == r.home && q.role != Role::Visitor && q.n != r.n).collect();
    if r.role == Role::Visitor {
        return Vec::new();
    }
    let mut out = Vec::new();
    let word = |q: &Resident, f: &'static str, m: &'static str| if q.person.sex == Sex::Female { f } else { m };
    let children: Vec<&&Resident> = home.iter().filter(|q| q.person.age == Age::Child).collect();
    let adults: Vec<&&Resident> = home.iter().filter(|q| q.person.age == Age::Adult).collect();
    let elder = home.iter().find(|q| q.person.age == Age::Elder);
    // A household is an elder, perhaps, their grown child and that one's partner, and
    // the children of those two (people::household_of).
    match r.person.age {
        Age::Adult => {
            if let Some(p) = adults.first() {
                out.push(("partner", given(&p.person.name)));
                out.push(("partner_word", word(p, "wife", "husband").into()));
            }
            if let Some(c) = children.first() {
                out.push(("child", given(&c.person.name)));
                out.push(("child_word", word(c, "daughter", "son").into()));
            }
            if children.len() >= 2 {
                out.push(("children", number(children.len() as i64)));
                out.push(("child2", given(&children[1].person.name)));
            }
            // The elder is the first grown one's mother or father, the other's by marriage.
            if let Some(e) = elder {
                let own = r.member == e.member + 1;
                out.push(("elder", given(&e.person.name)));
                out.push(("elder_word", if own { word(e, "mother", "father") } else { word(e, "mother-in-law", "father-in-law") }.into()));
            }
        }
        Age::Elder => {
            if let Some(a) = adults.iter().find(|a| a.member == r.member + 1) {
                out.push(("grown", given(&a.person.name)));
                out.push(("grown_word", word(a, "daughter", "son").into()));
            }
            if let Some(c) = children.first() {
                out.push(("grandchild", given(&c.person.name)));
                out.push(("grandchild_word", word(c, "granddaughter", "grandson").into()));
            }
            if children.len() >= 2 {
                out.push(("grandchildren", number(children.len() as i64)));
            }
        }
        Age::Child => {
            if let Some(p) = adults.first() {
                out.push(("parent", given(&p.person.name)));
                out.push(("parent_word", word(p, "mother", "father").into()));
            }
            if let Some(s) = children.first() {
                out.push(("sibling", given(&s.person.name)));
                out.push(("sibling_word", word(s, "sister", "brother").into()));
            }
            if let Some(e) = elder {
                out.push(("elder", given(&e.person.name)));
                out.push(("elder_word", word(e, "grandmother", "grandfather").into()));
            }
        }
    }
    out
}

/// A place a line names, and where it was said to be from where the speaker stood: for
/// checking that what is said is true of the world.
#[derive(Clone, Debug, PartialEq)]
pub struct Mention {
    pub name: String,
    pub compass: &'static str,
    pub metres: f32,
    /// The line that named it.
    pub line: String,
}

/// Something someone could speak of: the section of lines.txt that speaks of it, what its
/// slots are filled with, and the place it names, if any.
#[derive(Clone, Debug)]
struct Fact {
    section: &'static str,
    slots: Vec<(&'static str, String)>,
    named: Option<Mention>,
}

impl Fact {
    fn new(section: &'static str, slots: Vec<(&'static str, String)>) -> Fact {
        Fact { section, slots, named: None }
    }
}

/// The section for a named place of `kind`.
fn sight_section(kind: PlaceKind) -> Option<&'static str> {
    Some(match kind {
        PlaceKind::River => "sight river",
        PlaceKind::Lake => "sight lake",
        PlaceKind::Bay | PlaceKind::Inlet => "sight bay",
        PlaceKind::Peak => "sight peak",
        PlaceKind::Falls => "sight falls",
        PlaceKind::Tor => "sight tor",
        PlaceKind::Landmark(l) => match l {
            Landmark::Ruins => "sight ruins",
            Landmark::Stones => "sight stones",
            Landmark::Cairn => "sight cairn",
            Landmark::Shrine => "sight shrine",
            Landmark::Lookout => "sight lookout",
            Landmark::Camp => "sight camp",
            Landmark::Arch => "sight arch",
            Landmark::Hut => "sight hut",
            Landmark::Landing => "sight landing",
        },
        _ => return None,
    })
}

/// What `town`'s people know of the country about, said from `here` (continent-local):
/// a fact for each named place and stretch of country near, the nearer the likelier.
fn country_facts(town: &Town, here: Vec2) -> Vec<Fact> {
    let mut out = Vec::new();
    let place = |name: &str, to: Vec2| {
        let d = to - here;
        let metres = d.length() / m(1.0);
        let compass = compass(d);
        (metres, compass, Mention { name: name.to_string(), compass, metres, line: String::new() })
    };
    for s in &town.lore.sights {
        let Some(section) = sight_section(s.kind) else { continue };
        let (metres, compass, mention) = place(&s.name, s.nearest(here));
        // Water running by the houses is spoken of as here, not off one way.
        let near = metres < 120.0 && matches!(s.kind, PlaceKind::River | PlaceKind::Lake | PlaceKind::Bay | PlaceKind::Inlet);
        let section = if near { "sight water here" } else { section };
        let slots = vec![("sight", s.name.clone()), ("compass", compass.to_string()), ("distance", distance(metres)), ("walk", walking(metres * 1.25))];
        out.push(Fact { section, slots, named: Some(mention) });
    }
    for g in &town.lore.grounds {
        let Some((word, section)) = ground_word(g.biome) else { continue };
        let (metres, compass, _) = place(word, g.at);
        out.push(Fact::new(section, vec![("ground", word.to_string()), ("compass", compass.to_string()), ("distance", distance(metres))]));
    }
    if let Some(c) = &town.lore.country {
        out.push(Fact::new("country", vec![("country", c.clone())]));
    }
    out
}

/// What `r` of `town` might speak of besides the day: their household, their trade, their
/// kin and friends elsewhere, the board and the markets of the neighbours on `day`, if it
/// is known.
fn life_facts(town: &Town, r: &Resident, day: Option<i64>) -> Vec<Fact> {
    let mut out = Vec::new();
    let home = household(town, r);
    let has = |k: &str| home.iter().any(|h| h.0 == k);
    let section = match r.person.age {
        Age::Adult if has("child2") => Some("home family"),
        Age::Adult if has("child") => Some("home child"),
        Age::Adult if has("partner") => Some("home couple"),
        Age::Adult if r.role != Role::Visitor => Some("home alone"),
        Age::Elder if has("grandchild") => Some("home grandchildren"),
        Age::Elder if has("grown") => Some("home grown"),
        Age::Elder => Some("home elder alone"),
        Age::Child if has("sibling") => Some("home sibling"),
        Age::Child if has("parent") => Some("home parent"),
        _ => None,
    };
    if let Some(s) = section {
        out.push(Fact::new(s, home.clone()));
    }
    if has("elder") && r.person.age == Age::Adult {
        out.push(Fact::new("home elder", home.clone()));
    }
    if has("elder") && r.person.age == Age::Child {
        out.push(Fact::new("home grandparent", home.clone()));
    }
    let trade = match r.person.trade {
        Trade::Woodcutter => Some("trade woodcutter"),
        Trade::Forager => Some("trade forager"),
        Trade::Fisher => Some("trade fisher"),
        Trade::Hunter => Some("trade hunter"),
        Trade::Smith => Some("trade smith"),
        Trade::Weaver => Some("trade weaver"),
        Trade::Beekeeper => Some("trade beekeeper"),
        Trade::Farmer => Some("trade farmer"),
        Trade::Herder => Some("trade herder"),
        Trade::Mason => Some("trade mason"),
        Trade::Innkeeper => Some("trade innkeeper"),
        Trade::Merchant => Some("trade merchant"),
        Trade::None | Trade::Traveller => None,
    };
    if let (Some(t), false) = (trade, r.person.age == Age::Child) {
        out.push(Fact::new(t, home.clone()));
    }
    for t in ties(town, r) {
        let section = match t.tie {
            Tie::Kin => "tie kin",
            Tie::Friend => "tie friend",
        };
        out.push(Fact::new(section, vec![("kin", given(&t.name)), ("kin_full", t.name.clone()), ("kin_town", t.town.clone()), ("kin_walk", walking(t.metres))]));
    }
    let Some(day) = day else { return out };
    // What is pinned on the board this week, theirs or a neighbour's.
    for q in notices::for_week(town, notices::week_of(day)) {
        let mine = q.who == r.n;
        let asker = given(&q.name);
        let (section, mut slots) = match &q.errand {
            Errand::Gather { what, count } => (if mine { "board mine gather" } else { "board gather" }, vec![("what", what.to_string()), ("count", number(*count as i64))]),
            Errand::Lost { what, near } => (if mine { "board mine lost" } else { "board lost" }, vec![("what", what.to_string()), ("near", near.clone())]),
            Errand::Carry { what, kin, town: to, .. } => (if mine { "board mine carry" } else { "board carry" }, vec![("what", what.to_string()), ("relation", kin.to_string()), ("to", to.clone())]),
        };
        slots.push(("asker", asker));
        out.push(Fact::new(section, slots));
    }
    // The next market days of the neighbours their people walk to.
    for (road, end) in town.abroad.out.roads.iter().zip(&town.abroad.out.ends) {
        if !end.market {
            continue;
        }
        let Some(name) = town.neighbours.iter().find(|n| n.k == road.to).map(|n| n.name.clone()) else { continue };
        if let Some(n) = (0..=7).find(|&n| calendar::is_market_day_of(end.kind, end.seed, day + n)) {
            out.push(Fact::new("market there", vec![("there", name), ("there_in", days_ahead(n)), ("there_walk", walking(road.length() / m(1.0)))]));
        }
    }
    out
}

// Saying when and how long, as people say it.

const NUMBERS: [&str; 21] = [
    "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen",
    "nineteen", "twenty",
];
const ORDINALS: [&str; 13] = ["", "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh", "twelfth"];

/// `n` in words, up to twenty, and in figures above.
pub fn number(n: i64) -> String {
    match usize::try_from(n) {
        Ok(k) if k < NUMBERS.len() => NUMBERS[k].into(),
        _ => n.to_string(),
    }
}

/// The `n`th, from the first, in words up to the twelfth.
pub fn ordinal(n: i64) -> String {
    match usize::try_from(n) {
        Ok(k) if (1..ORDINALS.len()).contains(&k) => ORDINALS[k].into(),
        _ => {
            let tail = match (n % 10, n % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            format!("{n}{tail}")
        }
    }
}

/// How fast someone walks the country, in metres an hour: an ordinary steady pace, with
/// a little lost to stiles and hills.
pub const WALKING: f32 = 4500.0;
const MILE: f32 = 1609.0;

/// How far `metres` is, roughly, as people say it: "a stone's throw", "just down the
/// lane", "a mile or so", "a few miles".
pub fn distance(metres: f32) -> String {
    let miles = metres / MILE;
    match metres {
        d if d < 60.0 => "a stone's throw".into(),
        d if d < 300.0 => "just down the lane".into(),
        d if d < 900.0 => "not half a mile".into(),
        _ if miles < 1.6 => "a mile or so".into(),
        _ if miles < 3.5 => "a couple of miles".into(),
        _ if miles < 8.0 => "a few miles".into(),
        _ if miles < 20.0 => "a good many miles".into(),
        _ => "a long way off".into(),
    }
}

/// About how long a walk of `metres` takes at an ordinary pace (see [`WALKING`]), as
/// people say it: "only a few minutes' walk", "about an hour's walk", "about half a day's
/// walk", "more than a day's walk".
pub fn walking(metres: f32) -> String {
    let hours = metres / WALKING;
    match hours {
        h if h < 0.15 => "only a few minutes' walk".into(),
        h if h < 0.35 => "about a quarter of an hour's walk".into(),
        h if h < 0.7 => "about half an hour's walk".into(),
        h if h < 1.4 => "about an hour's walk".into(),
        h if h < 2.6 => "a couple of hours' walk".into(),
        h if h < 4.5 => "about a morning's walk".into(),
        h if h < 7.0 => "about half a day's walk".into(),
        h if h < 11.0 => "a good day's walk".into(),
        _ => "more than a day's walk".into(),
    }
}

/// The part of the day `hour` falls in, said from `now`: "this morning", "this
/// afternoon", "this evening", "tonight", or "in a while" if it is the part it is now.
pub fn part_from(hour: f32, now: f32) -> &'static str {
    let part = |h: f32| match h {
        h if h < 12.0 => 0,
        h if h < 17.0 => 1,
        h if h < 21.0 => 2,
        _ => 3,
    };
    if part(hour) == part(now) {
        return "in a while";
    }
    ["this morning", "this afternoon", "this evening", "tonight"][part(hour)]
}

/// How far ahead day `n` from today is: "today", "tomorrow", "in three days", "in a
/// week".
pub fn days_ahead(n: i64) -> String {
    match n {
        i64::MIN..=0 => "today".into(),
        1 => "tomorrow".into(),
        2 => "the day after tomorrow".into(),
        7 => "in a week".into(),
        8 | 9 => "in a week or so".into(),
        13..=15 => "in a fortnight".into(),
        n if n >= 21 => format!("in {} weeks or so", number((n as f32 / 7.0).round() as i64)),
        n => format!("in {} days", number(n)),
    }
}

/// How long ago day `n` back from today was: "yesterday", "four days back", "a fortnight
/// back".
pub fn days_back(n: i64) -> String {
    match n {
        i64::MIN..=0 => "today".into(),
        1 => "yesterday".into(),
        2 => "the day before yesterday".into(),
        7 => "a week back".into(),
        8 | 9 => "a week or so back".into(),
        13..=15 => "a fortnight back".into(),
        n if n >= 21 => format!("{} weeks or so back", number((n as f32 / 7.0).round() as i64)),
        n => format!("{} days back", number(n)),
    }
}

/// A count of years, as it is said: "less than a year", "a year", "twelve years", "more
/// than forty years".
pub fn years(n: i64) -> String {
    match n {
        i64::MIN..=0 => "less than a year".into(),
        1 => "a year".into(),
        2..=20 => format!("{} years", number(n)),
        n => format!("more than {} years", ["twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty"][((n / 10) as usize).clamp(2, 8) - 2]),
    }
}

/// The way from one point to another across the ground, as it is said: "north",
/// "south-east". The world's +x is east and its +z south.
pub fn compass(way: Vec2) -> &'static str {
    // Clockwise from east, as the angle of +z from +x turns.
    const POINTS: [&str; 8] = ["east", "south-east", "south", "south-west", "west", "north-west", "north", "north-east"];
    let turn = way.y.atan2(way.x).rem_euclid(std::f32::consts::TAU);
    POINTS[((turn / std::f32::consts::FRAC_PI_4).round() as usize) % 8]
}

// A conversation.

/// What a conversation draws on: who it is with, their day, and when it is.
pub struct Ctx<'a> {
    pub town: &'a Town,
    pub r: &'a Resident,
    pub plan: &'a Plan,
    /// Which day of the world it is (see `villagers::day_number`), the hour, the time of
    /// year, the world's year and the days to a year.
    pub day: i64,
    pub hour: f32,
    pub date: f32,
    pub year: u32,
    pub year_days: f32,
    /// How many times they have been met before.
    pub met: u32,
    /// Where they stand, continent-local.
    pub here: Vec3,
    /// Who is visiting their settlement today (#218): `Villagers::folk`.
    pub folk: Folk,
}

/// What the player can say.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Topic {
    /// What they are about, and since when.
    Doing,
    /// Where they will be later today.
    Later,
    /// The place they live, and how long they have.
    Place,
    /// What day it is: the week, the season, the market and the festivals.
    Day,
    /// The way to the `n`th of the places [`Ctx::ways`] lists.
    Way(usize),
    Farewell,
    /// The country about: its tors, rivers, woods and ruins, and how far off (#218).
    Country,
    /// What is going on, and the people they know in the settlements near (#218).
    News,
}

/// Somewhere to ask the way to: what it is called, and where its middle is,
/// continent-local.
#[derive(Clone, Debug)]
pub struct Way {
    pub name: String,
    pub at: Vec2,
}

/// Where someone away on a trip is on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Leg {
    Going,
    There,
    Home,
}

/// The sections of lines.txt for someone away from home on a trip (#217).
const ABROAD: [&str; 12] = [
    "abroad going kin",
    "abroad going friend",
    "abroad going market",
    "abroad going errand",
    "abroad there kin",
    "abroad there friend",
    "abroad there market",
    "abroad there errand",
    "abroad home",
    "abroad later day",
    "abroad later night",
    "abroad later home",
];

/// The stays a person goes through in a day that are not where they slept.
fn is_bed(s: &Stay) -> bool {
    s.spot.task == Task::Lie
}

/// Whether a task is a piece of work rather than standing about.
fn working(t: Task) -> bool {
    !matches!(t, Task::Stand | Task::Talk | Task::Sit | Task::SitLow | Task::Lie | Task::Sketch | Task::Row)
}

impl<'a> Ctx<'a> {
    fn seed(&self, k: i32) -> u32 {
        hash2(self.r.person.seed, k, 0x7a1c)
    }

    /// Their age in years: drawn from who they are, and for a grown one the world's
    /// years added, as they have lived through them.
    pub fn age(&self) -> i64 {
        let u = (self.seed(1) % 1000) as i64;
        match self.r.person.age {
            Age::Child => 5 + u % 8,
            Age::Adult => 19 + u % 36 + self.year as i64,
            Age::Elder => 62 + u % 22 + self.year as i64,
        }
    }

    /// How many years they have lived where they do, or None if all their life. A
    /// visitor's home is their hamlet, and the hamlet's years are spoken of as theirs.
    pub fn years_here(&self) -> Option<i64> {
        let u = (self.seed(2) % 1000) as i64;
        match self.r.person.age {
            Age::Child => None,
            // Some came from elsewhere, before the world's first year or since.
            _ if u % 5 < 2 => None,
            // They came this many years before the world's first, and have lived through
            // its years since.
            _ => Some(1 + u % (self.age() - 18 - self.year as i64).clamp(1, 30) + self.year as i64),
        }
    }

    /// Where they are in their day.
    fn now(&self) -> Now {
        self.plan.now(self.hour)
    }

    /// The stay they are at or walking to, by index.
    fn current(&self) -> usize {
        match self.now() {
            Now::At(i) => i,
            Now::Walking(i, _) => (i + 1).min(self.plan.stays.len() - 1),
        }
    }

    /// Where stay `s` is, as they would say it.
    pub fn spoken(&self, s: &Stay) -> String {
        let (town, r) = (self.town, self.r);
        if s.spot.inside == Some(AWAY) {
            // Away on a trip to a neighbour (#217), not at home: out on the road or there
            // now, or, for a stay to come, the place they go to.
            if let Some(g) = self.plan.trip.as_ref().filter(|_| r.from.is_none()) {
                let now = std::ptr::eq(s, &self.plan.stays[self.current()]) && self.away().is_some();
                return match self.leg().filter(|_| now) {
                    Some(Leg::There) => "away from home".into(),
                    Some(_) => "the road".into(),
                    None => g.town.clone(),
                };
            }
            return match r.from.and_then(|h| town.hamlets.get(h)) {
                Some(h) => format!("home to {}", h.name),
                None => "home".into(),
            };
        }
        let inside = s.spot.inside.filter(|&b| b != AWAY);
        let door = match town.places.get(s.place).map(|p| p.what) {
            Some(Where::Door(i)) => Some(i),
            _ => inside,
        };
        if let Some(i) = door {
            // The garden, the yard and the house are home; the trade is the workshop.
            let work = working(s.spot.task) && !matches!(s.spot.task, Task::Hoe | Task::Sweep | Task::Fetch | Task::Feed | Task::Carry | Task::Milk);
            if i == r.home && s.spot.task == Task::Hoe && s.spot.inside.is_none() {
                return "the garden".into();
            }
            return match town.plots[i].purpose {
                Purpose::Tavern if i == r.home && work => "the tavern".into(),
                Purpose::Smithy if i == r.home && work => "the forge".into(),
                Purpose::Workplace(_) if i == r.home && work => "my workshop".into(),
                _ if i == r.home => "home".into(),
                Purpose::Home => "a neighbour's".into(),
                Purpose::Tavern => "the tavern".into(),
                Purpose::Smithy => "the forge".into(),
                Purpose::Workplace(_) => "the workshop".into(),
                p => format!("the {}", p.word()),
            };
        }
        match town.places.get(s.place).map(|p| p.what) {
            Some(Where::Stall(k)) if town.keeps(r.n) == Some(k) => "my stall".into(),
            Some(Where::Away(h)) => town.hamlets.get(h).map_or_else(|| "home".into(), |h| format!("home to {}", h.name)),
            _ => town.place_word(s.place),
        }
    }

    /// The first stay after the one they are at that is somewhere else, by index.
    fn next(&self) -> Option<usize> {
        let i = self.current();
        let here = self.spoken(&self.plan.stays[i]);
        (i + 1..self.plan.stays.len()).find(|&k| !is_bed(&self.plan.stays[k]) && self.spoken(&self.plan.stays[k]) != here)
    }

    /// Where they spend the evening, if not at home: the first stay begun after five
    /// that is out of the house.
    fn evening(&self) -> Option<usize> {
        let i = self.current();
        (i + 1..self.plan.stays.len()).find(|&k| {
            let s = &self.plan.stays[k];
            s.arrive >= 17.0 && !is_bed(s) && self.spoken(s) != "home" && !self.spoken(s).starts_with("home to")
        })
    }

    /// The next market day, as days from today, if the settlement keeps one.
    fn market_in(&self) -> Option<i64> {
        let every = calendar::market_every(self.town.kind);
        if self.town.market.is_empty() || every <= 0 {
            return None;
        }
        (1..=every * 2).find(|&n| self.town.market_on(self.day + n))
    }

    /// The festival coming soonest and how many days off, and the one gone most lately
    /// and how many days back.
    fn festivals(&self) -> (Option<(calendar::Festival, i64)>, Option<(calendar::Festival, i64)>) {
        let year = self.year_days.max(1.0).ceil() as i64;
        let coming = (1..=year).find_map(|n| calendar::festival_on(self.day + n, self.year_days).map(|f| (f, n)));
        // The day before a festival day of the same festival is its eve: count from its last.
        let gone = (1..=year).find_map(|n| calendar::festival_on(self.day - n, self.year_days).map(|f| (f, n)));
        (coming, gone)
    }

    /// The places to ask the way to: the nearest other settlement, and the haunts of
    /// this one that are not where they stand.
    pub fn ways(&self) -> Vec<Way> {
        let town = self.town;
        let here = flat(self.here);
        let mut out = Vec::new();
        // Away from home (#217), the way home, and the way on to where they are bound.
        if let Some(g) = self.away() {
            out.push(Way { name: town.name.clone(), at: flat(town.centre) });
            if let Some(nb) = town.neighbours.iter().find(|n| n.k == g.to) {
                out.push(Way { name: nb.name.clone(), at: nb.at });
            }
            return out;
        }
        if let Some(nb) = town.neighbours.first() {
            out.push(Way { name: nb.name.clone(), at: nb.at });
        }
        // Where their kin and friends live, and the nearest sights of the country (#218).
        for t in ties(town, self.r) {
            if let Some(nb) = town.neighbours.iter().find(|n| n.k == t.settlement).filter(|n| !out.iter().any(|w| w.name == n.name)) {
                out.push(Way { name: nb.name.clone(), at: nb.at });
            }
        }
        for s in town.lore.sights.iter().filter(|s| sight_section(s.kind).is_some() && s.nearest(here).distance(here) > m(200.0)).take(2) {
            out.push(Way { name: s.name.clone(), at: s.nearest(here) });
        }
        let mut haunt = |p: Option<usize>, name: &str| {
            if let Some(p) = p {
                let at = flat(town.places[p].at);
                if at.distance(here) > worldgen::scale::m(25.0) {
                    out.push(Way { name: name.into(), at });
                }
            }
        };
        haunt(town.tavern.map(|t| town.plots[t].place), "the tavern");
        haunt(town.shrine, "the shrine");
        haunt(town.wells.first().copied(), "the well");
        let water = town.river.as_ref().map_or_else(|| "the water".to_string(), |r| format!("the {}", r.trim_start_matches("The ")));
        haunt(town.water, &water);
        out
    }

    /// What there is to say to them now, after `asked` ways asked: each topic, with the
    /// words the player says.
    pub fn topics(&self, asked: usize) -> Vec<(Topic, String)> {
        let away = self.away().is_some();
        let mut out = vec![
            (Topic::Doing, if self.r.person.age == Age::Child { "What are you up to?".into() } else if away { "Where are you bound?".into() } else { "What are you about today?".into() }),
            (Topic::Later, if away { "Will you be home tonight?".into() } else { "Where will you be later on?".into() }),
            (Topic::Place, format!("Tell me about {}.", self.town.name)),
            (Topic::Country, "What is there to see round about?".into()),
            (Topic::News, if self.r.person.age == Age::Child { "Who lives in your house?".into() } else { "Any news? Do you know folk nearby?".into() }),
            (Topic::Day, "What day is it? Is there a market soon?".into()),
        ];
        let ways = self.ways();
        if !ways.is_empty() {
            let k = asked % ways.len();
            out.push((Topic::Way(k), format!("Which way to {}?", ways[k].name)));
        }
        out.push((Topic::Farewell, if self.met >= 3 { "Until next time.".into() } else { "Farewell.".into() }));
        out
    }

    /// What fills slot `slot` of a line, now.
    fn slot(&self, slot: &str) -> Option<String> {
        if let Some(word) = base(self.town, self.r, self.hour, self.date, slot) {
            return Some(word);
        }
        let stays = &self.plan.stays;
        let i = self.current();
        let s = &stays[i];
        Some(match slot {
            "place" => self.spoken(s),
            "doing" => match s.spot.task {
                t if working(t) => t.word().into(),
                _ => return None,
            },
            "next" => self.spoken(&stays[self.next()?]),
            "next_part" => part_from(stays[self.next()?].arrive, self.hour).into(),
            "evening" => self.spoken(&stays[self.evening()?]),
            "age" => number(self.age()),
            "years" => years(self.years_here()?),
            "market" => days_ahead(self.market_in()?),
            "festival" => self.festivals().0?.0.name().into(),
            "festival_in" => days_ahead(self.festivals().0?.1),
            "gone" => self.festivals().1?.0.name().into(),
            "gone_ago" => days_back(self.festivals().1?.1),
            "today_festival" => calendar::festival_on(self.day, self.year_days)?.name().into(),
            "weekday" => ordinal(day::weekday(self.day) + 1),
            "rest_in" => days_ahead((day::REST_DAY - day::weekday(self.day)).rem_euclid(day::WEEK)),
            "season_day" => {
                let quarter = (self.year_days / 4.0).max(1.0);
                ordinal(((self.date.rem_euclid(1.0) * 4.0).fract() * quarter).floor() as i64 + 1)
            }
            // A trip to a neighbour today (#217): where to, whom to see there and what
            // they are to them, and how far is still to walk.
            "to" => self.plan.trip.as_ref()?.town.clone(),
            "host" => given(&self.host()?.1),
            "host_tie" => match self.host()?.0 {
                Tie::Kin => "cousin".into(),
                Tie::Friend => "friend".into(),
            },
            // As a distance, as the way is given: the hours they take on the road are the
            // world's, which are longer than an ordinary walk of it would be.
            "left_walk" => distance(self.left()?),
            "back_part" => {
                let g = self.plan.trip.as_ref()?;
                part_from(g.back.min(23.0), self.hour).into()
            }
            _ => return None,
        })
    }

    /// Their trip today, if they are away on it now: on the road to a neighbour or back,
    /// or there (#217).
    pub fn away(&self) -> Option<&Going> {
        self.plan.trip.as_ref().filter(|g| g.away(self.hour))
    }

    /// Where they are on a trip they are away on: on the road there, there, or on the
    /// road home.
    fn leg(&self) -> Option<Leg> {
        let (g, h) = (self.away()?, self.hour);
        Some(match g.night {
            Night::Over if h >= g.leave => Leg::Home,
            Night::Over => Leg::There,
            _ if h < g.there => Leg::Going,
            Night::Away => Leg::There,
            Night::None if h < g.leave => Leg::There,
            Night::None => Leg::Home,
        })
    }

    /// How far they have still to walk, in metres, on the road.
    fn left(&self) -> Option<f32> {
        let g = self.away()?;
        let road = self.town.abroad.out.roads.get(g.road)?;
        let (t0, t1) = match self.leg()? {
            Leg::Going => (g.out, g.there),
            Leg::Home => (g.leave, g.back),
            Leg::There => return None,
        };
        let k = ((self.hour - t0) / (t1 - t0).max(1e-3)).clamp(0.0, 1.0);
        Some(road.length() * (1.0 - k) / m(1.0))
    }

    /// Whom they go to see on their trip, and what they are to them, by name.
    fn host(&self) -> Option<(Tie, String)> {
        let host = self.plan.trip.as_ref()?.host?;
        let name = self.town.lore.kin.iter().find(|k| k.0 == host)?.1.clone();
        let me = Someone { settlement: self.town.k, home: self.r.home, member: self.r.member };
        let tie = self.town.abroad.out.ties.iter().find(|l| l.other(me) == Some(host))?.tie;
        Some((tie, name))
    }

    /// How someone away on a trip is, in a few words, for the talk window: "on the road to
    /// Brindle", "visiting Brindle", "on the way home from Brindle".
    pub fn away_word(&self) -> Option<String> {
        let g = self.away()?;
        Some(match self.leg()? {
            Leg::Going => format!("on the road to {}", g.town),
            Leg::There => format!("visiting {}", g.town),
            Leg::Home => format!("on the way home from {}", g.town),
        })
    }

    /// The sections that speak of a trip they are away on, from where they are on it.
    fn away_section(&self, what: &str) -> Option<&'static str> {
        let g = self.away()?;
        let why = match g.why {
            Why::Kin => "kin",
            Why::Friend => "friend",
            Why::Market => "market",
            Why::Errand => "errand",
        };
        let leg = match self.leg()? {
            Leg::Going => "going",
            Leg::There => "there",
            Leg::Home => "home",
        };
        let name = match (what, leg) {
            ("later", "home") => "abroad later home".to_string(),
            ("later", _) if g.night == Night::Away => "abroad later night".into(),
            ("later", _) => "abroad later day".into(),
            (_, "home") => "abroad home".into(),
            _ => format!("abroad {leg} {why}"),
        };
        ABROAD.iter().find(|s| **s == name).copied()
    }

    /// One line of `f`'s section, picked by `pick`, its slots filled from the fact first.
    fn said_of(&self, f: &Fact, pick: u32) -> Option<String> {
        let lines = section(f.section);
        let n = lines.len().max(1);
        let look = |slot: &str| f.slots.iter().find(|s| s.0 == slot).map(|s| s.1.clone()).or_else(|| self.slot(slot));
        (0..lines.len()).find_map(|k| fill_with(lines[(pick as usize + k) % n], &look))
    }

    /// One of `facts`, picked by `pick`, said: the first that can be from there on, with
    /// the place it names; and the index of the one said.
    fn one_of(&self, facts: &[Fact], pick: u32, not: Option<usize>) -> Option<(usize, String, Option<Mention>)> {
        let n = facts.len();
        (0..n).map(|k| (pick as usize + k) % n).filter(|&i| Some(i) != not).find_map(|i| self.said_of(&facts[i], pick / 7).map(|s| (i, s.clone(), facts[i].named.clone().map(|n| Mention { line: s, ..n }))))
    }

    /// What is going on that they would tell of: guests in from elsewhere, a trip of their
    /// own today, what is on the board, the neighbours' markets.
    fn news_facts(&self) -> Vec<Fact> {
        let mut out = Vec::new();
        for g in &self.folk.guests {
            let section = match (g.mine, g.why) {
                (true, _) => "guest mine",
                (false, Why::Market) => "guest market",
                (false, _) => "guest other",
            };
            let tie = if g.why == Why::Kin { "cousin" } else { "friend" };
            let mut slots = vec![("guest", given(&g.name)), ("guest_full", g.name.clone()), ("guest_from", g.from.clone()), ("guest_tie", tie.into())];
            if g.night {
                slots.push(("guest_night", "They're stopping the night.".into()));
            }
            out.push(Fact::new(section, slots));
        }
        if let Some(g) = self.plan.trip.as_ref().filter(|g| !g.away(self.hour)) {
            let section = match (self.hour < g.out, g.why) {
                (true, Why::Kin | Why::Friend) => self.host().map(|_| "trip later see"),
                (true, Why::Market) => Some("trip later market"),
                (true, Why::Errand) => Some("trip later errand"),
                (false, _) => Some("trip back"),
            };
            out.extend(section.map(|s| Fact::new(s, Vec::new())));
        }
        out.extend(life_facts(self.town, self.r, Some(self.day)).into_iter().filter(|f| f.section.starts_with("board") || f.section == "market there"));
        out
    }

    /// Everything they say to `topic`, and the places it names, as said from where they
    /// stand.
    pub fn answer_said(&self, topic: Topic) -> (String, Vec<Mention>) {
        let p = |k: i32| self.pick(30 + k);
        let here = flat(self.here);
        let child = self.r.person.age == Age::Child;
        let mut said: Vec<String> = Vec::new();
        let mut named = Vec::new();
        match topic {
            Topic::Country => {
                let mut facts = country_facts(self.town, here);
                if child {
                    for f in &mut facts {
                        f.section = if f.named.is_some() { "child sight" } else { "child ground" };
                    }
                }
                if let Some((i, s, n)) = self.one_of(&facts, p(1), None) {
                    said.push(s);
                    named.extend(n);
                    if let Some((_, s, n)) = self.one_of(&facts, p(2), Some(i)) {
                        said.push(s);
                        named.extend(n);
                    }
                }
                if said.is_empty() {
                    said.extend(self.line(if child { "country none child" } else { "country none" }, p(3)));
                }
            }
            Topic::News => {
                let life = life_facts(self.town, self.r, None);
                if child {
                    let home: Vec<Fact> = life.into_iter().filter(|f| f.section.starts_with("home")).collect();
                    said.extend(self.one_of(&home, p(4), None).map(|s| s.1));
                    said.extend(self.line("news child", p(5)));
                } else {
                    let news = self.news_facts();
                    said.extend(self.one_of(&news, p(6), None).map(|s| s.1));
                    let kin: Vec<Fact> = life.iter().filter(|f| f.section.starts_with("tie")).cloned().collect();
                    match self.one_of(&kin, p(7), None) {
                        Some(s) => said.push(s.1),
                        // With nobody elsewhere, the folk at home.
                        None => {
                            let home: Vec<Fact> = life.into_iter().filter(|f| f.section.starts_with("home")).collect();
                            said.extend(self.one_of(&home, p(9), None).map(|s| s.1));
                        }
                    }
                    if said.is_empty() {
                        said.extend(self.line("news none", p(8)));
                    }
                }
            }
            _ => return (self.answer_plain(topic), Vec::new()),
        }
        if said.is_empty() {
            said.push("Well, there's not much I can tell you about that.".into());
        }
        (said.join(" "), named)
    }

    /// One line of section `name`, picked by `pick`, with its slots filled: the first
    /// that can be.
    fn line(&self, name: &str, pick: u32) -> Option<String> {
        let lines = section(name);
        let n = lines.len().max(1);
        (0..lines.len()).find_map(|k| fill_with(lines[(pick as usize + k) % n], &|slot| self.slot(slot)))
    }

    /// The first of `names` with a line that can be said.
    fn first_of(&self, names: &[&str], pick: u32) -> Option<String> {
        names.iter().find_map(|n| self.line(n, pick))
    }

    fn pick(&self, k: i32) -> u32 {
        hash2(self.r.person.seed, self.met as i32 * 131 + self.day as i32, k)
    }

    /// What they say first, the window opened: a greeting, as they would greet the player
    /// met so often, and a word of what they are about.
    pub fn opening(&self) -> String {
        // Met away from home, on the road or in another settlement (#217), not welcomed
        // as if in their own.
        let open = if self.away().is_some() { "open abroad" } else { opening_section(self.r, self.met) };
        let open = self.line(open, self.pick(1)).unwrap_or_else(|| format!("Welcome to {}.", self.town.name));
        match self.doing() {
            Some(doing) => format!("{open} {doing}"),
            None => open,
        }
    }

    /// What they are about now, and since when.
    fn doing(&self) -> Option<String> {
        if let Some(name) = self.away_section("doing") {
            return self.line(name, self.pick(2));
        }
        let s = &self.plan.stays[self.current()];
        let rest = day::weekday(self.day) == day::REST_DAY;
        let names: &[&str] = match self.now() {
            _ if self.r.person.age == Age::Child && self.spoken(s) == "home" => &["doing child home", "doing child"],
            _ if self.r.person.age == Age::Child => &["doing child", "doing about"],
            _ if self.r.role == Role::Visitor => &["doing visitor", "doing about"],
            Now::Walking(..) => &["doing walking", "doing about"],
            Now::At(_) if self.spoken(s) == "my stall" => &["doing stall", "doing work"],
            Now::At(_) if self.spoken(s) == "home" => &["doing home", "doing about"],
            Now::At(_) if working(s.spot.task) => &["doing work", "doing about"],
            Now::At(_) => &["doing about", "doing home"],
        };
        let said = self.first_of(names, self.pick(2))?;
        // On the day of rest, a word for it from anyone not at work.
        match self.line("doing rest", self.pick(3)).filter(|_| rest && !working(s.spot.task) && self.r.role != Role::Visitor) {
            Some(more) => Some(format!("{said} {more}")),
            None => Some(said),
        }
    }

    /// What they say to `topic`.
    pub fn answer(&self, topic: Topic) -> String {
        self.answer_said(topic).0
    }

    /// What they say to the topics that name no place of the country.
    fn answer_plain(&self, topic: Topic) -> String {
        let child = self.r.person.age == Age::Child;
        let p = |k: i32| self.pick(10 + k);
        let mut said: Vec<String> = Vec::new();
        // A trip of their own today that they are not away on: still to come, or done.
        let trip = self.news_facts().into_iter().find(|f| f.section.starts_with("trip"));
        match topic {
            Topic::Doing => {
                said.extend(self.doing());
                // At their work, now and then a word about it.
                let s = &self.plan.stays[self.current()];
                if self.away().is_none() && working(s.spot.task) && !child && p(14) % 2 == 0 {
                    let trade: Vec<Fact> = life_facts(self.town, self.r, None).into_iter().filter(|f| f.section.starts_with("trade")).collect();
                    said.extend(self.one_of(&trade, p(15), None).map(|s| s.1));
                }
                said.extend(trip.as_ref().filter(|f| f.section == "trip back").and_then(|f| self.said_of(f, p(13))));
            }
            Topic::Later if self.away().is_some() => said.extend(self.away_section("later").and_then(|s| self.line(s, p(1)))),
            Topic::Later if trip.as_ref().is_some_and(|f| f.section != "trip back") => said.extend(trip.as_ref().and_then(|f| self.said_of(f, p(1)))),
            Topic::Later => {
                let next = self.line("later next", p(1));
                let evening = self.evening().filter(|&e| Some(e) != self.next()).and_then(|_| self.line("later evening", p(2)));
                said.extend(next.clone());
                said.extend(evening);
                if said.len() < 2 {
                    // With nowhere else to be today: here till bed, or, late on, done.
                    let rest = match next {
                        Some(_) => "later bed",
                        None if self.hour < 17.0 => "later here",
                        None => "later done",
                    };
                    said.extend(self.line(rest, p(3)));
                }
            }
            Topic::Place => {
                let years = match (self.r.role, self.r.person.age, self.years_here()) {
                    (Role::Visitor, ..) => self.line("remark visitor", p(4)),
                    (_, Age::Child, _) => self.line("place child", p(4)),
                    (_, Age::Elder, None) => self.line("place elder", p(4)),
                    (_, _, None) => self.line("place born", p(4)),
                    (_, _, Some(_)) => self.line("place came", p(4)),
                };
                said.extend(years);
                // Then their household or their trade, or failing those the river, the
                // tree or the next village.
                let own: Vec<Fact> = life_facts(self.town, self.r, None).into_iter().filter(|f| f.section.starts_with("home") || f.section.starts_with("trade")).collect();
                let mine = self.one_of(&own, p(5), None).map(|s| s.1);
                let about = ["remark river", "remark tree", "remark neighbour"];
                let start = p(5) as usize % about.len();
                said.extend(mine.or_else(|| (0..about.len()).find_map(|k| self.line(about[(start + k) % about.len()], p(6)))));
            }
            Topic::Day => {
                said.extend(self.line(if child { "day child" } else { "day date" }, p(7)));
                if calendar::festival_on(self.day, self.year_days).is_some() {
                    said.extend(self.line("festival today", p(8)));
                } else if self.town.market_on(self.day) {
                    said.extend(self.line("market today", p(8)));
                } else {
                    said.extend(self.first_of(&["market next", "market none"], p(8)));
                }
                // The festival nearer in time, coming or gone.
                let (coming, gone) = self.festivals();
                let soon = match (coming, gone) {
                    _ if calendar::festival_on(self.day, self.year_days).is_some() => None,
                    (Some(c), Some(g)) => Some(if g.1 < c.1 { "festival gone" } else { "festival soon" }),
                    (Some(_), None) => Some("festival soon"),
                    (None, Some(_)) => Some("festival gone"),
                    (None, None) => None,
                };
                said.extend(soon.and_then(|s| self.line(s, p(9))));
                if day::weekday(self.day) == day::REST_DAY {
                    said.extend(self.line("rest today", p(10)));
                }
            }
            Topic::Way(k) => {
                let ways = self.ways();
                if let Some(w) = ways.get(k % ways.len().max(1)) {
                    let d = w.at - flat(self.here);
                    // The lanes and the trails wind: a little further than the crow flies,
                    // in the world's own metres.
                    let metres = d.length() / worldgen::scale::m(1.0) * 1.25;
                    let look = |slot: &str| match slot {
                        "target" => Some(w.name.clone()),
                        "distance" => Some(distance(metres)),
                        "walk" => Some(walking(metres)),
                        "compass" => Some(compass(d).to_string()),
                        s => self.slot(s),
                    };
                    let lines = section(if child { "way child" } else { "way" });
                    let n = lines.len().max(1);
                    said.extend((0..lines.len()).find_map(|j| fill_with(lines[(p(11) as usize + j) % n], &look)));
                }
            }
            Topic::Farewell => {
                let name = match (child, self.met) {
                    (true, _) => "farewell child",
                    (_, 0..=2) => "farewell",
                    _ => "farewell friend",
                };
                said.extend(self.line(name, p(12)));
            }
            // Said by answer_said.
            Topic::Country | Topic::News => {}
        }
        if said.is_empty() {
            return "Well, there's not much I can tell you about that.".into();
        }
        said.join(" ")
    }
}

/// Every section the greetings use, for checking lines.txt.
#[cfg(test)]
pub const SECTIONS: [&str; 13] = [
    "open first",
    "open again",
    "open often",
    "open child",
    "remark river",
    "remark neighbour",
    "remark tree",
    "remark season",
    "remark trade",
    "remark child",
    "remark elder",
    "open visitor",
    "remark visitor",
];

/// Every section a conversation uses besides, for checking lines.txt.
#[cfg(test)]
pub const TALK_SECTIONS: &[&str] = &[
    "sight river",
    "sight lake",
    "sight bay",
    "sight peak",
    "sight falls",
    "sight tor",
    "sight ruins",
    "sight stones",
    "sight cairn",
    "sight shrine",
    "sight lookout",
    "sight camp",
    "sight arch",
    "sight hut",
    "sight landing",
    "sight water here",
    "ground woods",
    "ground moor",
    "ground wet",
    "ground sea",
    "ground dry",
    "country",
    "child sight",
    "child ground",
    "home family",
    "home child",
    "home couple",
    "home alone",
    "home grandchildren",
    "home grown",
    "home elder alone",
    "home sibling",
    "home parent",
    "home elder",
    "home grandparent",
    "trade woodcutter",
    "trade forager",
    "trade fisher",
    "trade hunter",
    "trade smith",
    "trade weaver",
    "trade beekeeper",
    "trade farmer",
    "trade herder",
    "trade mason",
    "trade innkeeper",
    "trade merchant",
    "tie kin",
    "tie friend",
    "board mine gather",
    "board gather",
    "board mine lost",
    "board lost",
    "board mine carry",
    "board carry",
    "market there",
    "guest mine",
    "guest market",
    "guest other",
    "trip later see",
    "trip later market",
    "trip later errand",
    "trip back",
    "open abroad",
    "country none",
    "country none child",
    "news child",
    "news none",

    "doing visitor",
    "doing child",
    "doing child home",
    "doing walking",
    "doing stall",
    "doing home",
    "doing work",
    "doing about",
    "doing rest",
    "later next",
    "later evening",
    "later bed",
    "later done",
    "later here",
    "place child",
    "place elder",
    "place born",
    "place came",
    "day date",
    "day child",
    "market today",
    "market next",
    "market none",
    "festival today",
    "festival soon",
    "festival gone",
    "rest today",
    "way",
    "way child",
    "farewell",
    "farewell friend",
    "farewell child",
];

#[cfg(test)]
pub fn lines_of(name: &str) -> Vec<&'static str> {
    section(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_is_said_in_rough_miles_and_a_walk_at_a_persons_pace() {
        assert_eq!(distance(30.0), "a stone's throw");
        assert_eq!(distance(150.0), "just down the lane");
        assert_eq!(distance(600.0), "not half a mile");
        assert_eq!(distance(1800.0), "a mile or so");
        assert_eq!(distance(4000.0), "a couple of miles");
        assert_eq!(distance(9000.0), "a few miles");
        assert_eq!(distance(20000.0), "a good many miles");
        assert_eq!(distance(60000.0), "a long way off");
        assert_eq!(walking(150.0), "only a few minutes' walk");
        assert_eq!(walking(2200.0), "about half an hour's walk");
        assert_eq!(walking(4500.0), "about an hour's walk");
        assert_eq!(walking(27000.0), "about half a day's walk");
        assert_eq!(walking(40000.0), "a good day's walk");
        assert_eq!(walking(80000.0), "more than a day's walk");
    }

    #[test]
    fn later_is_said_by_the_part_of_the_day_not_the_clock() {
        assert_eq!(part_from(15.0, 9.0), "this afternoon");
        assert_eq!(part_from(19.0, 9.0), "this evening");
        assert_eq!(part_from(22.0, 18.0), "tonight");
        assert_eq!(part_from(10.0, 9.0), "in a while");
    }

    #[test]
    fn days_and_years_are_counted_as_people_count_them() {
        assert_eq!(days_ahead(0), "today");
        assert_eq!(days_ahead(1), "tomorrow");
        assert_eq!(days_ahead(2), "the day after tomorrow");
        assert_eq!(days_ahead(3), "in three days");
        assert_eq!(days_ahead(7), "in a week");
        assert_eq!(days_ahead(11), "in eleven days");
        assert_eq!(days_ahead(14), "in a fortnight");
        assert_eq!(days_ahead(28), "in four weeks or so");
        assert_eq!(days_back(1), "yesterday");
        assert_eq!(days_back(5), "five days back");
        assert_eq!(days_back(14), "a fortnight back");
        assert_eq!(years(0), "less than a year");
        assert_eq!(years(1), "a year");
        assert_eq!(years(12), "twelve years");
        assert_eq!(years(47), "more than forty years");
        assert_eq!(ordinal(3), "third");
        assert_eq!(ordinal(22), "22nd");
        assert_eq!(number(25), "25");
    }

    /// The biggest settlement of the test continent, a village and a hamlet, with their
    /// people.
    fn some_towns() -> &'static Vec<Town> {
        use std::sync::OnceLock;
        use worldgen::settlements::Kind;
        static T: OnceLock<Vec<Town>> = OnceLock::new();
        T.get_or_init(|| {
            let c = super::super::tests::continent();
            let net = &c.trails;
            let mut pick = Vec::new();
            pick.extend((0..net.settlements.len()).max_by_key(|&k| (net.settlements[k].kind, std::cmp::Reverse(k))));
            for want in [Kind::Village, Kind::Village, Kind::Hamlet] {
                pick.extend((0..net.settlements.len()).find(|&k| net.settlements[k].kind == want && !pick.contains(&k)));
            }
            pick.into_iter().filter_map(|k| Town::build(c, super::super::tests::SEED, (0, 0), k)).collect()
        })
    }

    const WORKDAY: i64 = 7 * 40 + 1;

    /// How many different things the people of each settlement say, and how often two say
    /// the same: printed, for the report (#218), and held to a floor.
    #[test]
    fn people_rarely_say_the_same_thing() {
        let year_days = crate::season::DEFAULT_YEAR_DAYS;
        let mut worst: f32 = 1.0;
        for town in some_towns() {
            let day = WORKDAY;
            let plans = day::plans(town, day, year_days);
            let date = (day as f32 / year_days).fract();
            let mut said: std::collections::HashMap<&str, Vec<String>> = Default::default();
            let own: Vec<&Resident> = town.residents.iter().filter(|r| r.role != Role::Visitor).collect();
            for r in &own {
                let plan = &plans[r.n];
                let here = plan.stays[0].spot.at;
                let c = Ctx { town, r, plan, day, hour: 10.5, date, year: 2, year_days, met: 0, here, folk: Folk::default() };
                said.entry("greeting").or_default().push(greeting(town, r, 0, 10.5, date));
                said.entry("opening").or_default().push(c.opening());
                for (topic, _) in c.topics(0) {
                    let key = match topic {
                        Topic::Doing => "doing",
                        Topic::Later => "later",
                        Topic::Place => "place",
                        Topic::Day => "day",
                        Topic::Way(_) => "way",
                        Topic::Farewell => "farewell",
                        Topic::Country => "country",
                        Topic::News => "news",
                    };
                    said.entry(key).or_default().push(c.answer(topic));
                }
                // A few of them, each to something else, to read.
                if r.n % 9 == 4 {
                    let topics = c.topics(0);
                    let (topic, asked) = &topics[(r.n / 9) % (topics.len() - 1)];
                    println!("  {} of {}, asked \"{asked}\": {}", r.person.name, town.name, c.answer(*topic));
                }
            }
            let mut keys: Vec<&&str> = said.keys().collect();
            keys.sort();
            let mut out = format!("{} ({} people):", town.name, own.len());
            for k in keys {
                let all = &said[*k];
                let distinct: std::collections::HashSet<&String> = all.iter().collect();
                // Of everyone, the share whose words someone else says too.
                let shared = all.iter().filter(|s| all.iter().filter(|t| t == s).count() > 1).count();
                out += &format!(" {k} {}/{} distinct, {:.0}% shared;", distinct.len(), all.len(), 100.0 * shared as f32 / all.len() as f32);
                if *k == "greeting" {
                    worst = worst.min(distinct.len() as f32 / all.len() as f32);
                }
            }
            // Every sentence said, to anything, and how many say each.
            let mut by: std::collections::HashMap<String, std::collections::HashSet<usize>> = Default::default();
            for all in said.values() {
                for (i, s) in all.iter().enumerate() {
                    for sentence in s.split_inclusive(['.', '!', '?']).map(str::trim).filter(|t| t.len() > 2) {
                        by.entry(sentence.to_string()).or_default().insert(i);
                    }
                }
            }
            let one = by.values().filter(|w| w.len() == 1).count();
            out += &format!(" sentences {} different, {:.0}% said by one person only", by.len(), 100.0 * one as f32 / by.len().max(1) as f32);
            println!("{out}");
        }
        println!("fewest distinct greetings: {:.0}%", worst * 100.0);
    }

    /// The way a compass point says, as a unit vector across the ground (+x east, +z
    /// south).
    fn way_of(point: &str) -> Vec2 {
        const POINTS: [&str; 8] = ["east", "south-east", "south", "south-west", "west", "north-west", "north", "north-east"];
        let k = POINTS.iter().position(|p| *p == point).unwrap_or_else(|| panic!("no such point: {point}"));
        Vec2::from_angle(k as f32 * std::f32::consts::FRAC_PI_4)
    }

    /// Checks `said`, naming `n` from `here`, against the world: a place of that name is
    /// there, about as far as said, and the way said.
    fn true_of_the_world(c: &Continent, here: Vec2, n: &Mention, said: &str, who: &str) {
        let places: Vec<&Named> = c.trails.names.places.iter().filter(|p| p.name == n.name).collect();
        assert!(!places.is_empty(), "{who} names {}, which is nowhere: {said}", n.name);
        // Where they say it is: so far that way.
        let claimed = here + way_of(n.compass) * n.metres * m(1.0);
        let ok = places.iter().any(|p| {
            let off = p.distance(here) / m(1.0);
            // Within a compass point either side, and as far off as they said.
            (off - n.metres).abs() < 1.0 && p.distance(claimed) <= n.metres * m(1.0) * 0.4 + m(5.0)
        });
        assert!(ok, "{who} says {} is {} to the {} ({:.0} m): {said}", n.name, distance(n.metres), n.compass, n.metres);
        // And the line says so: the way, and the distance or the walk if it says either.
        let line = &n.line;
        assert!(said.contains(line.as_str()), "{who}: {line} not in {said}");
        assert!(line.contains(n.compass) || n.metres < 120.0, "{who} names the way wrong: {line}");
        let far = ["a stone's throw", "just down the lane", "not half a mile", "a mile or so", "a couple of miles", "a few miles", "a good many miles", "a long way off"];
        if far.iter().any(|f| line.contains(f)) {
            assert!(line.contains(&distance(n.metres)), "{who} says the distance wrong ({:.0} m): {line}", n.metres);
        }
        if line.contains("'s walk") || line.contains("' walk") {
            assert!(line.contains(&walking(n.metres * 1.25)), "{who} says the walk wrong ({:.0} m): {line}", n.metres);
        }
    }

    #[test]
    fn what_people_say_of_the_country_is_true_of_the_world() {
        let c = super::super::tests::continent();
        let year_days = crate::season::DEFAULT_YEAR_DAYS;
        let mut checked = 0;
        let mut kinds = std::collections::HashSet::new();
        for town in some_towns() {
            assert!(!town.lore.sights.is_empty(), "{} knows no places about it", town.name);
            for day in [WORKDAY, WORKDAY + 2, WORKDAY + 5] {
                let plans = day::plans(town, day, year_days);
                let date = (day as f32 / year_days).fract();
                for r in town.residents.iter().filter(|r| r.role != Role::Visitor) {
                    for (k, hour) in [8.0, 11.5, 15.0, 19.0].into_iter().enumerate() {
                        let plan = &plans[r.n];
                        let here = match plan.now(hour) {
                            Now::At(i) | Now::Walking(i, _) => plan.stays[i].spot.at,
                        };
                        let met = (r.n + k) as u32 % 5;
                        let ctx = Ctx { town, r, plan, day, hour, date, year: 2, year_days, met, here, folk: Folk::default() };
                        let who = format!("{} of {}", r.person.name, town.name);
                        let (said, named) = ctx.answer_said(Topic::Country);
                        assert!(!said.contains('{') && !said.is_empty(), "{who}: {said}");
                        for n in &named {
                            true_of_the_world(c, flat(here), n, &said, &who);
                            checked += 1;
                            kinds.insert(n.name.clone());
                        }
                        let (said, n) = greeting_said(town, r, met, hour, date);
                        assert!(!said.contains('{'), "{who}: {said}");
                        if let Some(n) = n {
                            // Said of somewhere far enough that it lies the same way from
                            // anywhere in the settlement: checked from the green, with room
                            // for where they stand.
                            assert!(n.metres >= GREETING_FROM, "{who}: {said}");
                            true_of_the_world(c, flat(town.centre), &n, &said, &who);
                            checked += 1;
                        }
                    }
                }
            }
            // What lies about, each stretch of country where it is said to be.
            for g in &town.lore.grounds {
                assert_eq!(biome_at(c, g.at), Some(g.biome), "{}: {:?} not at {:?}", town.name, g.biome, g.at);
            }
            println!("{}: {:?}; {:?}; {:?}", town.name, town.lore.sights.iter().map(|s| (&s.name, s.kind)).collect::<Vec<_>>(), town.lore.grounds.iter().map(|g| g.biome).collect::<Vec<_>>(), town.lore.country);
        }
        assert!(checked > 100, "only {checked} places named");
        println!("{checked} namings checked, of {} places", kinds.len());
    }

    #[test]
    fn kin_and_friends_are_named_as_their_own_settlement_names_them() {
        let c = super::super::tests::continent();
        let mut named = 0;
        for town in some_towns() {
            for r in &town.residents {
                for t in ties(town, r) {
                    let other = Town::build(c, super::super::tests::SEED, (0, 0), t.settlement).expect("their settlement");
                    assert_eq!(other.name, t.town);
                    // Someone of that name lives there, and has a tie back to this one.
                    let them = other.residents.iter().find(|q| q.home == t.who.home && q.member == t.who.member && q.role != Role::Visitor).filter(|q| q.person.name == t.name);
                    let them = them.unwrap_or_else(|| panic!("{} of {} has {} in {}, who is not there", r.person.name, town.name, t.name, t.town));
                    assert!(ties(&other, them).iter().any(|b| b.name == r.person.name && b.tie == t.tie), "{} of {} does not know {} back", t.name, t.town, r.person.name);
                    named += 1;
                }
                if named > 12 {
                    return;
                }
            }
        }
        assert!(named > 0, "nobody has kin or friends elsewhere");
    }

    #[test]
    fn someone_met_away_from_home_says_where_they_are_from_and_bound() {
        let year_days = crate::season::DEFAULT_YEAR_DAYS;
        let mut seen = 0;
        let mut shown: Vec<usize> = Vec::new();
        for town in some_towns() {
            for day in WORKDAY..WORKDAY + 14 {
                let plans = day::plans(town, day, year_days);
                let date = (day as f32 / year_days).fract();
                for (n, plan) in plans.iter().enumerate() {
                    let Some(g) = plan.trip.as_ref() else { continue };
                    let r = &town.residents[n];
                    for hour in (0..48).map(|k| k as f32 * 0.5).filter(|&h| g.away(h)).step_by(3) {
                        let ctx = Ctx { town, r, plan, day, hour, date, year: 2, year_days, met: 0, here: town.centre, folk: Folk::default() };
                        let who = format!("{} of {} at {hour}", r.person.name, town.name);
                        let open = ctx.opening();
                        assert!(!open.contains("Welcome to") && !open.contains("{"), "{who}: {open}");
                        assert!(open.contains(&g.town) || open.contains(&town.name), "{who}, away to {}: {open}", g.town);
                        assert!(ctx.away_word().is_some_and(|w| w.contains(&g.town)), "{who}");
                        for (topic, _) in ctx.topics(0) {
                            let said = ctx.answer(topic);
                            assert!(!said.contains('{') && !said.is_empty(), "{who} {topic:?}: {said}");
                        }
                        // The way home and the way on, not the haunts of home.
                        assert!(ctx.ways().iter().any(|w| w.name == town.name), "{who}");
                        if !shown.contains(&r.n) && shown.len() < 6 {
                            shown.push(r.n);
                            println!("{who} ({}): {open} | {} | {}", ctx.away_word().unwrap(), ctx.answer(Topic::Later), ctx.answer(Topic::News));
                        }
                        seen += 1;
                    }
                }
            }
        }
        assert!(seen > 0, "nobody away in a fortnight");
    }

    #[test]
    fn every_section_has_lines_and_every_slot_is_one_that_is_filled() {
        for name in ABROAD.iter().chain(TALK_SECTIONS).chain(SECTIONS.iter()) {
            assert!(!section(name).is_empty(), "lines.txt has no [{name}]");
        }
        let known = [
            "town", "neighbour", "river", "season", "hamlet", "time", "trade", "place", "doing", "next", "next_part", "evening", "age", "years", "market", "festival", "festival_in", "gone", "gone_ago",
            "today_festival", "weekday", "rest_in", "season_day", "target", "distance", "compass", "walk", "sight", "ground", "country", "partner", "partner_word", "child", "child_word", "child2",
            "children", "elder", "elder_word", "grown", "grown_word", "grandchild", "grandchild_word", "grandchildren", "parent", "parent_word", "sibling", "sibling_word", "kin", "kin_full",
            "kin_town", "kin_walk", "asker", "what", "count", "near", "relation", "to", "there", "there_in", "there_walk", "guest", "guest_full", "guest_from", "guest_tie", "guest_night", "host",
            "host_tie", "left_walk", "back_part",
        ];
        for line in LINES.lines().filter(|l| !l.trim_start().starts_with('#')) {
            let mut rest = line;
            while let Some(open) = rest.find('{') {
                let close = rest[open..].find('}').expect("a closed slot") + open;
                assert!(known.contains(&&rest[open + 1..close]), "an unknown slot in: {line}");
                rest = &rest[close + 1..];
            }
        }
        assert_eq!(sentences("so far. about an hour on? yes! fine"), "so far. About an hour on? Yes! Fine");
    }

    #[test]
    fn the_way_is_given_by_the_compass() {
        // +x is east, +z south.
        assert_eq!(compass(Vec2::new(1.0, 0.0)), "east");
        assert_eq!(compass(Vec2::new(0.0, 1.0)), "south");
        assert_eq!(compass(Vec2::new(0.0, -1.0)), "north");
        assert_eq!(compass(Vec2::new(-1.0, -1.0)), "north-west");
        assert_eq!(compass(Vec2::new(1.0, 0.9)), "south-east");
    }
}
