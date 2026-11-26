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
use worldgen::noise::hash2;
use worldgen::settlements::{calendar, layout::Purpose};

use super::{
    day::{self, Now, Plan, Stay},
    lanes::flat,
    town::{AWAY, Resident, Role, Town, Where},
};
use crate::character::Task;
use crate::people::{Age, Trade};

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
    Some(capital(&out))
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
    let h = |k: i32| hash2(r.person.seed, met as i32, k);
    let open = opening_section(r, met);
    // What they talk of: anyone of the places about, and their own concerns.
    let mut about: Vec<&str> = vec!["remark season", "remark neighbour", "remark river", "remark tree"];
    match r.role {
        Role::Child => about = vec!["remark child", "remark child", "remark tree", "remark neighbour"],
        Role::Elder => about.extend(["remark elder", "remark elder"]),
        Role::Worker | Role::Seller | Role::Innkeeper => about.push("remark trade"),
        Role::Homemaker => {}
        Role::Visitor => about = vec!["remark visitor", "remark visitor", "remark season"],
    }
    let start = h(2) as usize % about.len();
    let remark = (0..about.len()).find_map(|k| one(&section(about[(start + k) % about.len()]), h(3), town, r, hour, date));
    let opening = one(&section(open), h(1), town, r, hour, date).unwrap_or_else(|| format!("Welcome to {}.", town.name));
    match remark {
        Some(remark) => format!("{opening} {remark}"),
        None => opening,
    }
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

/// The hour of the clock `hour` (0 to 24) is at, as it is said: "first light" near
/// `sunrise`, "dusk" near `sunset`, "midday" and "midnight", and otherwise to the
/// nearest half hour, with the part of the day it is in: "half past three in the
/// afternoon".
pub fn clock(hour: f32, sunrise: f32, sunset: f32) -> String {
    let hour = hour.rem_euclid(24.0);
    if (hour - sunrise).abs() < 0.5 {
        return "first light".into();
    }
    if (hour - sunset).abs() < 0.4 {
        return "dusk".into();
    }
    let halves = (hour * 2.0).round() as i64;
    let (whole, half) = (halves.div_euclid(2).rem_euclid(24), halves % 2 == 1);
    match (whole, half) {
        (12, false) => return "midday".into(),
        (0, false) => return "midnight".into(),
        _ => {}
    }
    let on_the_clock = if whole % 12 == 0 { 12 } else { whole % 12 };
    let part = match whole {
        0..=11 => "in the morning",
        12..=16 => "in the afternoon",
        17..=20 => "in the evening",
        _ => "at night",
    };
    let said = number(on_the_clock);
    if half { format!("half past {said} {part}") } else { format!("{said} {part}") }
}

/// A while of `hours`, as it is said: "a few minutes", "half an hour", "a couple of
/// hours", "five hours".
pub fn span(hours: f32) -> String {
    let h = hours.max(0.0);
    match h {
        h if h < 0.2 => "a few minutes".into(),
        h if h < 0.4 => "a quarter of an hour".into(),
        h if h < 0.75 => "half an hour".into(),
        h if h < 1.25 => "an hour".into(),
        h if h < 1.75 => "an hour and a half".into(),
        h if h < 2.5 => "a couple of hours".into(),
        h => format!("{} hours", number(h.round() as i64)),
    }
}

/// A walk of `hours`, as it is said: "a few minutes' walk", "an hour's walk", "two hours'
/// walk".
pub fn walk(hours: f32) -> String {
    let s = span(hours);
    if s.ends_with('s') { format!("{s}' walk") } else { format!("{s}'s walk") }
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
}

/// Somewhere to ask the way to: what it is called, and where its middle is,
/// continent-local.
#[derive(Clone, Debug)]
pub struct Way {
    pub name: String,
    pub at: Vec2,
}

/// The stays a person goes through in a day that are not where they slept.
fn is_bed(s: &Stay) -> bool {
    s.spot.task == Task::Lie
}

/// Whether a task is a piece of work rather than standing about.
fn working(t: Task) -> bool {
    !matches!(t, Task::Stand | Task::Talk | Task::Sit | Task::SitLow | Task::Lie | Task::Sketch | Task::Row)
}

impl<'a> Ctx<'a> {
    fn sunrise(&self) -> f32 {
        24.0 - day::sunset(self.date)
    }

    fn clock(&self, hour: f32) -> String {
        clock(hour, self.sunrise(), day::sunset(self.date))
    }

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

    /// When they will be home to bed.
    fn bed_at(&self) -> Option<f32> {
        self.plan.stays.iter().rev().find(|s| is_bed(s)).map(|s| s.arrive).filter(|&h| h > self.hour && h < 24.0)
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
        if let Some(nb) = town.neighbours.first() {
            out.push(Way { name: nb.name.clone(), at: nb.at });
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
        let mut out = vec![
            (Topic::Doing, if self.r.person.age == Age::Child { "What are you up to?".into() } else { "What are you about today?".into() }),
            (Topic::Later, "Where will you be later on?".into()),
            (Topic::Place, format!("Tell me about {}.", self.town.name)),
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
            "since" => self.clock(s.arrive),
            "for" => span(self.hour - s.arrive),
            "until" => self.clock(s.leave),
            "left" => span(s.arrive - self.hour),
            "due" => self.clock(s.arrive),
            "woke" => self.clock(stays.first().filter(|b| is_bed(b))?.leave),
            "next" => self.spoken(&stays[self.next()?]),
            "next_at" => self.clock(stays[self.next()?].arrive),
            "next_in" => span(stays[self.next()? - 1].leave - self.hour),
            "evening" => self.spoken(&stays[self.evening()?]),
            "evening_at" => self.clock(stays[self.evening()?].arrive),
            "bed_at" => self.clock(self.bed_at()?),
            "back_at" => self.clock(stays.iter().rev().find(|s| s.spot.inside != Some(AWAY) && !matches!(self.town.places.get(s.place).map(|p| p.what), Some(Where::Away(_))))?.leave),
            "now" => self.clock(self.hour),
            "age" => number(self.age()),
            "years" => years(self.years_here()?),
            "market" => days_ahead(self.market_in()?),
            "closes" => self.clock(calendar::MARKET_CLOSES),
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
            _ => return None,
        })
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
        let open = self.line(opening_section(self.r, self.met), self.pick(1)).unwrap_or_else(|| format!("Welcome to {}.", self.town.name));
        match self.doing() {
            Some(doing) => format!("{open} {doing}"),
            None => open,
        }
    }

    /// What they are about now, and since when.
    fn doing(&self) -> Option<String> {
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
        let child = self.r.person.age == Age::Child;
        let p = |k: i32| self.pick(10 + k);
        let mut said: Vec<String> = Vec::new();
        match topic {
            Topic::Doing => said.extend(self.doing()),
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
                let about = ["remark river", "remark tree", "remark neighbour"];
                let start = p(5) as usize % about.len();
                said.extend((0..about.len()).find_map(|k| self.line(about[(start + k) % about.len()], p(6))));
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
                    // The lanes wind: a little further than the crow flies.
                    let hours = d.length() * 1.25 / day::PACE;
                    let look = |slot: &str| match slot {
                        "target" => Some(w.name.clone()),
                        "walk" => Some(walk(hours)),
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
pub const TALK_SECTIONS: [&str; 32] = [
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
    fn the_clock_is_said_as_people_say_it() {
        let (rise, set) = (6.0, 18.0);
        assert_eq!(clock(6.1, rise, set), "first light");
        assert_eq!(clock(18.2, rise, set), "dusk");
        assert_eq!(clock(12.1, rise, set), "midday");
        assert_eq!(clock(0.1, rise, set), "midnight");
        assert_eq!(clock(8.0, rise, set), "eight in the morning");
        assert_eq!(clock(15.4, rise, set), "half past three in the afternoon");
        assert_eq!(clock(19.0, rise, set), "seven in the evening");
        assert_eq!(clock(22.0, rise, set), "ten at night");
        assert_eq!(clock(12.5, rise, set), "half past twelve in the afternoon");
        // Summer's first light comes sooner.
        assert_eq!(clock(4.4, 4.5, 19.5), "first light");
        assert_eq!(clock(6.0, 4.5, 19.5), "six in the morning");
    }

    #[test]
    fn a_while_is_said_in_round_terms() {
        assert_eq!(span(0.05), "a few minutes");
        assert_eq!(span(0.3), "a quarter of an hour");
        assert_eq!(span(0.5), "half an hour");
        assert_eq!(span(1.0), "an hour");
        assert_eq!(span(1.5), "an hour and a half");
        assert_eq!(span(2.2), "a couple of hours");
        assert_eq!(span(4.6), "five hours");
        assert_eq!(span(-1.0), "a few minutes");
        assert_eq!(walk(0.1), "a few minutes' walk");
        assert_eq!(walk(1.0), "an hour's walk");
        assert_eq!(walk(3.0), "three hours' walk");
        assert_eq!(walk(0.5), "half an hour's walk");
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
