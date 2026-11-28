//! Talking with someone of a settlement (#204): a window along the foot of the view, the
//! world's time held while it is open, with who they are, what they say, and a short
//! list of things to say back, chosen by number or by the mouse. What they say comes
//! from `villagers::talk`, read from their day and the calendar.

use crate::villagers::{
    Who,
    talk::{Ctx, Topic},
};

/// A talk going on.
#[derive(Clone, Debug)]
pub struct Talk {
    pub who: Who,
    pub name: String,
    /// Who they are, in a few words: "the weaver, of Ashford".
    pub about: String,
    /// How many times they had been met before this.
    pub met: u32,
    /// What they said last, and what the player said to it.
    pub said: String,
    pub asked: Option<String>,
    /// What the player can say now.
    pub choices: Vec<(Topic, String)>,
    /// What has been asked already, to show it so, and how many times the way.
    pub done: Vec<Topic>,
    pub ways: usize,
}

/// Who someone is, in a few words.
fn about(c: &Ctx) -> String {
    use crate::people::{Age, Trade};
    let r = c.r;
    let who = match (r.person.age, r.person.trade) {
        (Age::Child, _) => "a child".to_string(),
        (_, Trade::None | Trade::Traveller) if r.person.age == Age::Elder => "an elder".into(),
        (_, Trade::None | Trade::Traveller) => "a householder".into(),
        (_, t) => format!("the {}", t.word()),
    };
    // Away from home on a trip to a neighbour (#217).
    if let Some(away) = c.away_word() {
        return format!("{who}, of {}, {away}", c.town.name);
    }
    match r.from.and_then(|h| c.town.hamlets.get(h)) {
        Some(h) => format!("{who}, of {}, in {} for the market", h.name, c.town.name),
        None => format!("{who}, of {}", c.town.name),
    }
}

impl Talk {
    /// Opens a talk with `who`, called `name`, as `c` has them.
    pub fn open(c: &Ctx, who: Who, name: &str) -> Self {
        Talk { who, name: name.into(), about: about(c), met: c.met, said: c.opening(), asked: None, choices: c.topics(0), done: Vec::new(), ways: 0 }
    }

    /// Says the `k`th choice (from 0), as `c` has them now: false if it was to take
    /// leave, the talk over.
    pub fn choose(&mut self, c: &Ctx, k: usize) -> bool {
        let Some((topic, words)) = self.choices.get(k).cloned() else { return true };
        self.said = c.answer(topic);
        self.asked = Some(words);
        if let Topic::Way(_) = topic {
            self.ways += 1;
        }
        if !self.done.contains(&topic) {
            self.done.push(topic);
        }
        self.choices = c.topics(self.ways);
        topic != Topic::Farewell
    }

    /// The talk as plain text, for the log.
    pub fn text(&self) -> String {
        let mut out = format!("{} ({}): {}", self.name, self.about, self.said);
        for (k, (_, words)) in self.choices.iter().enumerate() {
            out += &format!("\n  {}. {words}", k + 1);
        }
        out
    }
}

const PANEL: egui::Color32 = egui::Color32::from_rgba_premultiplied(22, 27, 34, 238);
const EDGE: egui::Color32 = egui::Color32::from_rgb(86, 98, 112);
const INK: egui::Color32 = egui::Color32::from_rgb(240, 236, 226);
const SAID: egui::Color32 = egui::Color32::from_rgb(236, 214, 150);
const FAINT: egui::Color32 = egui::Color32::from_rgb(160, 168, 176);
const ASKED: egui::Color32 = egui::Color32::from_rgb(130, 138, 148);
const HOVER: egui::Color32 = egui::Color32::from_rgb(52, 62, 76);
/// The height of a row of choices.
const ROW: f32 = 24.0;
/// The window's width inside its margins, and how high above the foot of the view it
/// stands: low and wide rather than tall, the choices two to a row, so that it takes no
/// more than about a third of the view and whoever is talking stands clear above it (the
/// hotbar is put away while it is open).
const WIDTH: f32 = 760.0;
const LIFT: f32 = 6.0;

fn text(s: impl Into<String>, size: f32, color: egui::Color32) -> egui::RichText {
    egui::RichText::new(s).size(size).color(color)
}

/// Draws `talk` along the foot of the view, and returns the choice made, from 0: by a
/// number key or a click.
pub fn show(ctx: &egui::Context, talk: &Talk) -> Option<usize> {
    const KEYS: [egui::Key; 9] = [
        egui::Key::Num1,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num4,
        egui::Key::Num5,
        egui::Key::Num6,
        egui::Key::Num7,
        egui::Key::Num8,
        egui::Key::Num9,
    ];
    let mut picked = ctx.input(|i| KEYS.iter().take(talk.choices.len()).position(|&k| i.key_pressed(k)));
    let wide = WIDTH.min(ctx.content_rect().width() - 40.0);
    egui::Area::new(egui::Id::unique("talk")).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -LIFT]).fade_in(false).show(ctx, |ui| {
        egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0, EDGE)).corner_radius(10).inner_margin(egui::Margin::symmetric(18, 12)).show(ui, |ui| {
            ui.set_width(wide);
            // Words to read and choose, not text to select: no selection highlight, and
            // no text cursor over them.
            ui.style_mut().interaction.selectable_labels = false;
            ui.horizontal(|ui| {
                ui.label(text(&talk.name, 19.0, INK).strong());
                ui.label(text(&talk.about, 14.0, FAINT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let met = match talk.met {
                        0 => "first met".to_string(),
                        1 => "met once before".into(),
                        2 => "met twice before".into(),
                        n => format!("met {} times before", crate::villagers::talk::number(n as i64)),
                    };
                    ui.label(text(met, 12.0, FAINT));
                });
            });
            ui.add_space(4.0);
            if let Some(asked) = &talk.asked {
                ui.label(text(format!("\u{201c}{asked}\u{201d}"), 13.0, FAINT).italics());
                ui.add_space(2.0);
            }
            ui.label(text(&talk.said, 16.0, SAID));
            ui.add_space(6.0);
            // Each choice a row the width of its column, lit under the pointer, which shows
            // a hand over it, as a button does.
            let gap = 12.0;
            let column = (wide - gap) / 2.0;
            for (row, pair) in talk.choices.chunks(2).enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (j, (topic, words)) in pair.iter().enumerate() {
                        let k = row * 2 + j;
                        let (rect, response) = ui.allocate_exact_size(egui::vec2(column, ROW), egui::Sense::click());
                        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let lit = response.hovered();
                        if lit {
                            ui.painter().rect_filled(rect, 4.0, HOVER);
                        }
                        let color = match (lit, talk.done.contains(topic)) {
                            (true, _) => SAID,
                            (false, true) => ASKED,
                            (false, false) => INK,
                        };
                        let font = egui::FontId::proportional(14.0);
                        ui.painter().text(rect.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, format!("{}.  {words}", k + 1), font, color);
                        if response.clicked() {
                            picked = Some(k);
                        }
                    }
                });
            }
            ui.add_space(4.0);
            ui.label(text("A number or a click to speak.  Esc to take your leave.  The world waits while you talk.", 11.0, FAINT));
        });
    });
    picked
}
