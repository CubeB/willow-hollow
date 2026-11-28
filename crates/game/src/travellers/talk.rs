//! Talking with travellers (#212), in the same window as with the people of the
//! settlements (`dialogue`): where they come from, where they are bound, how the road is
//! and what news they have. What they say comes from `lines.txt` beside this file, filled
//! in from their journey: the settlements at either end of it, which day of it this is,
//! and how far they have still to go.
//!
//! A traveller has no place among the settlements' people, so a talk with one is known by
//! [`WHO`], which is no one of a settlement; the game asks [`is_traveller`] before it asks
//! the settlements about whoever it is talking with.

use std::collections::HashMap;

use glam::Vec2;
use worldgen::{
    noise::hash2,
    settlements::travel::{Kind, Work},
};

use crate::{
    dialogue::Talk,
    villagers::{
        Who,
        talk::{self as words, Topic},
    },
};

const LINES: &str = include_str!("lines.txt");

/// Who a traveller is to the talk window: no one of any settlement.
pub const WHO: Who = Who { cell: (i32::MIN, i32::MIN), k: usize::MAX, n: usize::MAX, id: usize::MAX };

/// Whether a talk going on is with a traveller rather than someone of a settlement.
pub fn is_traveller(who: Who) -> bool {
    who == WHO
}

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

/// What kind of traveller someone is, as the sections of lines.txt name them.
pub fn kind_word(kind: Kind, work: Work) -> &'static str {
    match (kind, work) {
        (Kind::Camper, _) | (_, Work::Camper) => "camper",
        (_, Work::Settler) => "settler",
        (_, Work::Merchant) => "merchant",
        _ => "boat",
    }
}

/// Someone on the road being talked with: who they are, and what their lines are filled
/// from.
#[derive(Clone, Debug)]
pub struct Traveller {
    /// Their party, and which of it they are, by the seed they are drawn from.
    pub party: u64,
    pub seed: u32,
    pub name: String,
    /// The sections of lines.txt that are theirs: "camper", "settler", "merchant", "boat".
    pub kind: &'static str,
    pub child: bool,
    /// How many times the player had talked with them before, this time out.
    pub met: u32,
    /// What fills the slots of their lines.
    pub slots: HashMap<&'static str, String>,
}

/// What a traveller's journey gives their lines: the names of the settlements they come
/// from and are bound for, which day of it this is and how many it takes, and the way and
/// the distance (in metres) to its end.
pub struct Journey {
    pub from: Option<String>,
    pub to: Option<String>,
    pub days: Option<(i64, i64)>,
    pub ahead: Option<Vec2>,
}

impl Traveller {
    #[allow(clippy::too_many_arguments)]
    pub fn new(party: u64, seed: u32, name: String, kind: &'static str, child: bool, met: u32, j: &Journey, hour: f32, date: f32) -> Self {
        let mut slots = HashMap::new();
        slots.insert("season", words::season(date).to_string());
        slots.insert("time", words::part_of_day(hour).to_string());
        if let Some(from) = &j.from {
            slots.insert("from", from.clone());
        }
        if let Some(to) = &j.to {
            slots.insert("to", to.clone());
        }
        if let Some((day, days)) = j.days {
            slots.insert("nth", words::ordinal(day + 1));
            slots.insert("left", words::days_ahead((days - 1 - day).max(0)));
        }
        if let Some(ahead) = j.ahead.filter(|a| a.length() > 1.0) {
            slots.insert("way", words::compass(ahead).to_string());
            slots.insert("far", words::distance(ahead.length()));
        }
        Traveller { party, seed, name, kind, child, met, slots }
    }

    /// Who they are, in a few words: "a settler, of Ashford, bound for Brindle".
    pub fn about(&self) -> String {
        let who = match (self.child, self.kind) {
            (true, _) => "a child of the party",
            (_, "camper") => "camping by the road",
            (_, "settler") => "a settler",
            (_, "merchant") => "a merchant",
            _ => "a boatman",
        };
        match (self.slots.get("from"), self.slots.get("to")) {
            (Some(from), Some(to)) if self.kind != "camper" => format!("{who}, of {from}, bound for {to}"),
            (Some(from), _) => format!("{who}, of {from}"),
            _ => who.to_string(),
        }
    }

    /// Fills the slots of `line`, or None if it has one there is nothing for.
    fn fill(&self, line: &str) -> Option<String> {
        let mut out = String::new();
        let mut rest = line;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let close = rest[open..].find('}')? + open;
            out.push_str(self.slots.get(&rest[open + 1..close])?);
            rest = &rest[close + 1..];
        }
        out.push_str(rest);
        // Begun with a capital, and each sentence after a full stop.
        let mut chars = out.chars();
        let first: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
        Some(first.replace(". t", ". T").replace(". i", ". I"))
    }

    /// One line of `topic`'s sections, theirs first, picked by who they are and how many
    /// times they have talked.
    fn line(&self, topic: &str) -> String {
        let own = section(&format!("{topic} {}", self.kind));
        let all = section(topic);
        let pick = hash2(self.seed, self.met as i32, topic.len() as i32 * 31) as usize;
        // Their own lines more often than not, where they have any.
        let lists: [&Vec<&str>; 2] = if pick % 3 != 0 && !own.is_empty() { [&own, &all] } else { [&all, &own] };
        for lines in lists {
            let n = lines.len();
            if let Some(said) = (0..n).find_map(|k| self.fill(lines[(pick / 3 + k) % n])) {
                return said;
            }
        }
        "Good day to you.".into()
    }

    /// What they say on being greeted.
    pub fn opening(&self) -> String {
        self.line("open")
    }

    /// What the player can say: the same few things each time, the last to take leave.
    pub fn topics() -> Vec<(Topic, String)> {
        vec![
            (Topic::Place, "Where are you from?".into()),
            (Topic::Later, "Where are you bound?".into()),
            (Topic::Way(0), "How is the road?".into()),
            (Topic::Day, "Any news?".into()),
            (Topic::Farewell, "Safe travels.".into()),
        ]
    }

    /// Their answer to `topic`.
    pub fn answer(&self, topic: Topic) -> String {
        self.line(match topic {
            Topic::Place => "from",
            Topic::Later => "bound",
            Topic::Way(_) => "road",
            Topic::Day | Topic::Doing | Topic::News | Topic::Country => "news",
            Topic::Farewell => "farewell",
        })
    }

    /// The talk window opened with them.
    pub fn open(&self) -> Talk {
        Talk { who: WHO, name: self.name.clone(), about: self.about(), met: self.met, said: self.opening(), asked: None, choices: Self::topics(), done: Vec::new(), ways: 0 }
    }

    /// Says the `k`th choice (from 0) in `talk`: false if it was to take leave.
    pub fn choose(&self, talk: &mut Talk, k: usize) -> bool {
        let Some((topic, said)) = talk.choices.get(k).cloned() else { return true };
        talk.said = self.answer(topic);
        talk.asked = Some(said);
        if !talk.done.contains(&topic) {
            talk.done.push(topic);
        }
        topic != Topic::Farewell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traveller(kind: &'static str, j: &Journey) -> Traveller {
        Traveller::new(9, 77, "Wenna".into(), kind, false, 0, j, 20.0, 0.4)
    }

    #[test]
    fn every_traveller_has_something_to_say_to_everything() {
        let full = Journey { from: Some("Ashford".into()), to: Some("Brindle".into()), days: Some((1, 4)), ahead: Some(Vec2::new(2500.0, -300.0)) };
        let bare = Journey { from: None, to: None, days: None, ahead: None };
        for kind in ["camper", "settler", "merchant", "boat"] {
            for j in [&full, &bare] {
                for met in 0..6 {
                    let t = Traveller { met, ..traveller(kind, j) };
                    for (topic, _) in Traveller::topics() {
                        let said = t.answer(topic);
                        assert!(!said.is_empty() && !said.contains('{'), "{kind} on {topic:?}: {said}");
                    }
                    assert!(!t.opening().contains('{'));
                }
            }
        }
        // Settlers say where they are bound and when they will be there.
        let t = traveller("settler", &full);
        assert!(t.about().contains("Ashford") && t.about().contains("Brindle"), "{}", t.about());
        assert!((0..12).any(|met| Traveller { met, ..traveller("settler", &full) }.answer(Topic::Later).contains("Brindle")));
        // A talk opened with them is with no one of a settlement, and taking leave ends it.
        let mut talk = t.open();
        assert!(is_traveller(talk.who));
        assert!(t.choose(&mut talk, 0) && talk.asked.is_some());
        let last = talk.choices.len() - 1;
        assert!(!t.choose(&mut talk, last));
    }

    #[test]
    fn every_slot_in_the_lines_is_one_that_is_filled() {
        let known = ["from", "to", "season", "time", "nth", "left", "way", "far"];
        for line in LINES.lines().filter(|l| !l.trim_start().starts_with('#')) {
            let mut rest = line;
            while let Some(open) = rest.find('{') {
                let close = rest[open..].find('}').expect("a closed slot") + open;
                assert!(known.contains(&&rest[open + 1..close]), "an unknown slot in: {line}");
                rest = &rest[close + 1..];
            }
        }
    }
}
