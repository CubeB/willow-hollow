//! People: the player's own figure, and everyone else's on the same body.
//!
//! A figure is 18 cells tall, each a little under 0.1 m, the scale the plants and
//! lanterns are built at: legs with knees, a torso, arms with elbows, a neck and a head
//! three cells each way. It is not part of the voxel world, since it moves: each part is
//! a handful of boxes drawn with the boats and the glider, turned about its joint. Who
//! someone is comes from their [`Look`]: their build, skin and hair, their clothes, and
//! what they carry. Hair, cloaks and skirts hang from the joints they would, so they go
//! with the body; `people.rs` makes a whole person's look from a seed.
//!
//! In the figure's own frame x is to its left hand side, y up from the feet, z ahead.

use std::sync::atomic::{AtomicU32, Ordering};

use glam::{DVec3, Vec2, Vec3};
use worldgen::scale::m;

use crate::{particles::ParticleInstance, player::Mode};

/// Cells from the soles to the crown.
const CELLS: f32 = 18.0;
/// One cell, in voxels.
const CELL: f32 = m(1.76) / CELLS;

/// Colours are sRGB.
pub type Rgb = [u8; 3];

const LEATHER: Rgb = [0x8d, 0x5c, 0x37];
const EYE: Rgb = [0x1d, 0x18, 0x15];
const ROLL: Rgb = [0xe0, 0xd5, 0xb8];
/// The glider furled: its pole, its cloth, and the tie about it (as vehicles.rs has them).
const POLE: Rgb = [123, 108, 94];
const FURL: Rgb = [220, 147, 133];
const TIE: Rgb = [237, 222, 199];
/// What tools are made of.
const WOOD: Rgb = [0x8a, 0x66, 0x40];
const IRON: Rgb = [0x5e, 0x60, 0x64];
const WICKER: Rgb = [0xb4, 0x8e, 0x56];
const CLAY: Rgb = [0xa8, 0x62, 0x3e];
const TIN: Rgb = [0x9a, 0x98, 0x90];
const GREENS: Rgb = [0x5a, 0x7a, 0x34];
const FLETCH: Rgb = [0xe2, 0xdc, 0xcc];
/// A beekeeper's veil, pale and fine enough to see through from inside.
const VEIL: Rgb = [0xe6, 0xe2, 0xd4];
/// The twigs of a besom.
const BESOM: Rgb = [0xa8, 0x8a, 0x52];
/// Cut grain bound in a sheaf, and a dressed block of stone (#64).
const SHEAF: Rgb = [0xc9, 0xa9, 0x5c];
const STONE: Rgb = [0x9c, 0x98, 0x8e];

/// How someone is built: the player's body, taller or shorter, broader or slighter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Build {
    /// The size of every cell against the player's.
    pub scale: f32,
    /// Breadth and depth of the body against the player's; the limbs thicken less.
    pub girth: f32,
    /// The head's size against the body's: more than 1 for a child.
    pub head: f32,
    /// How far the back is bent forward from the hips, in radians, with age.
    pub stoop: f32,
}

impl Build {
    pub const PLAYER: Build = Build { scale: 1.0, girth: 1.0, head: 1.0, stoop: 0.0 };

    /// Someone `metres` tall from the soles to the crown, with a head `head` the size
    /// of the player's against their body.
    pub fn standing(metres: f32, girth: f32, head: f32, stoop: f32) -> Self {
        Build { scale: metres / ((CELLS - 3.0 + 3.0 * head) * 1.76 / CELLS), girth, head, stoop }
    }

    /// From the soles to the crown, standing straight, in metres.
    pub fn metres(&self) -> f32 {
        (CELLS - 3.0 + 3.0 * self.head) * self.scale * 1.76 / CELLS
    }
}

/// How the hair is worn.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hair {
    Cropped,
    Short,
    Shoulder,
    Long,
    Plaited,
    Bun,
    TopKnot,
    Shaved,
    Receding,
}

impl Hair {
    #[cfg(test)]
    pub const ALL: [Hair; 9] = [Hair::Cropped, Hair::Short, Hair::Shoulder, Hair::Long, Hair::Plaited, Hair::Bun, Hair::TopKnot, Hair::Shaved, Hair::Receding];
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Beard {
    None,
    Moustache,
    Short,
    Full,
}

impl Beard {
    #[cfg(test)]
    pub const ALL: [Beard; 4] = [Beard::None, Beard::Moustache, Beard::Short, Beard::Full];
}

/// What is worn next to the skin: a tunic and trousers (the player's), or a smock over
/// trousers to the knee, or a dress to the shin, or a robe to the ankle.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Garment {
    Tunic,
    Smock,
    Dress,
    Robe,
}

impl Garment {
    #[cfg(test)]
    pub const ALL: [Garment; 4] = [Garment::Tunic, Garment::Smock, Garment::Dress, Garment::Robe];
}

/// What is worn over the garment, in the `over` colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Layer {
    None,
    /// From the waist to the knee.
    Apron,
    /// An apron with a bib over the chest: the smith's leather, the innkeeper's linen.
    Bib,
    Waistcoat,
    Cloak,
    Shawl,
}

impl Layer {
    #[cfg(test)]
    pub const ALL: [Layer; 6] = [Layer::None, Layer::Apron, Layer::Bib, Layer::Waistcoat, Layer::Cloak, Layer::Shawl];
}

/// What is worn on the head, in the `hat` colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Headwear {
    None,
    StrawHat,
    Cap,
    Hood,
    Headscarf,
    /// Cloth wound about the head, in hot country.
    Wrap,
    FurHat,
    /// The beekeeper's: a broad hat with a veil hung from its brim.
    Veil,
    /// The fisher's oilskin hat, its brim long behind.
    Souwester,
}

impl Headwear {
    #[cfg(test)]
    pub const ALL: [Headwear; 9] = [
        Headwear::None,
        Headwear::StrawHat,
        Headwear::Cap,
        Headwear::Hood,
        Headwear::Headscarf,
        Headwear::Wrap,
        Headwear::FurHat,
        Headwear::Veil,
        Headwear::Souwester,
    ];

    /// Covers the hair all round, so nothing of it hangs out.
    fn covers(self) -> bool {
        matches!(self, Headwear::Hood | Headwear::Headscarf | Headwear::Wrap | Headwear::Veil)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Footwear {
    Boots,
    Shoes,
    Sandals,
    Bare,
}

impl Footwear {
    #[cfg(test)]
    pub const ALL: [Footwear; 4] = [Footwear::Boots, Footwear::Shoes, Footwear::Sandals, Footwear::Bare];
}

/// What is carried, the signs of a trade, kept to a few simple boxes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Carried {
    None,
    /// Over the right shoulder, held by the haft.
    Axe,
    Hoe,
    Rod,
    /// Hung from a hand.
    Basket,
    Hammer,
    Smoker,
    Jug,
    /// Planted beside the left foot at each step.
    Staff,
    Crook,
    /// A walking stick, for the old.
    Stick,
    /// A bow and a quiver across the back.
    Bow,
    /// A purse at the belt.
    Purse,
    /// A wooden pail hung from the right hand, for fetching water (#204).
    Bucket,
    /// A besom, over the shoulder or swept along the ground before the feet.
    Broom,
    /// A bundle of firewood held in both arms before the chest.
    Load,
    // Out at work in the land (#64): the reaper's scythe and the sawyer's saw, over the
    // shoulder or in the hands; a sheaf of the harvest, and a dressed stone from the
    // quarry, held to the chest as the firewood is.
    Scythe,
    Saw,
    Sheaf,
    Block,
}

impl Carried {
    #[cfg(test)]
    pub const ALL: [Carried; 20] = [
        Carried::None,
        Carried::Axe,
        Carried::Hoe,
        Carried::Rod,
        Carried::Basket,
        Carried::Hammer,
        Carried::Smoker,
        Carried::Jug,
        Carried::Staff,
        Carried::Crook,
        Carried::Stick,
        Carried::Bow,
        Carried::Purse,
        Carried::Bucket,
        Carried::Broom,
        Carried::Load,
        Carried::Scythe,
        Carried::Saw,
        Carried::Sheaf,
        Carried::Block,
    ];
}

/// What sets one person apart from another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub skin: Rgb,
    pub hair: Rgb,
    /// The garment's body and sleeves.
    pub top: Rgb,
    /// The trousers, or the skirt of a dress or robe.
    pub bottom: Rgb,
    pub boots: Rgb,
    /// The scarf, and the tie of a plait.
    pub accent: Rgb,
    /// Carries a pack with a bedroll on it.
    pub pack: bool,
    pub build: Build,
    pub cut: Hair,
    pub beard: Beard,
    pub garment: Garment,
    pub layer: Layer,
    pub headwear: Headwear,
    pub footwear: Footwear,
    pub carried: Carried,
    /// The layer over the garment, and the headwear.
    pub over: Rgb,
    pub hat: Rgb,
    pub belt: Rgb,
    /// Wears the scarf; or else the neck shows.
    pub scarf: bool,
    /// Sleeves rolled to the elbow, for work.
    pub rolled: bool,
}

/// The player.
pub const WANDERER: Look = Look {
    skin: [0xd9, 0xa3, 0x7a],
    hair: [0x9a, 0x5a, 0x2c],
    top: [0x5f, 0x7d, 0x3a],
    bottom: [0x6b, 0x4a, 0x33],
    boots: [0x3b, 0x2d, 0x25],
    accent: [0xbd, 0x3a, 0x30],
    pack: true,
    build: Build::PLAYER,
    cut: Hair::Short,
    beard: Beard::None,
    garment: Garment::Tunic,
    layer: Layer::None,
    headwear: Headwear::None,
    footwear: Footwear::Boots,
    carried: Carried::None,
    over: [0x6b, 0x4a, 0x33],
    hat: [0x6b, 0x4a, 0x33],
    belt: LEATHER,
    scarf: true,
    rolled: false,
};

/// How a figure holds itself: each joint's turn about the axis through the hips, in
/// radians, positive swinging the limb back; left then right.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Pose {
    pub leg: [f32; 2],
    /// The knee, from straight.
    pub shin: [f32; 2],
    pub arm: [f32; 2],
    /// The elbow, from straight.
    pub fore: [f32; 2],
    /// The head, turned to its left.
    pub head: f32,
    /// How far the whole figure is raised, in voxels.
    pub lift: f32,
    /// How far the body leans forward from the hips.
    pub lean: f32,
    /// What is carried, shaken by the going: how far the pack rides up, in voxels, and
    /// how far the furled glider swings from where it is strapped, in radians.
    pub jiggle: [f32; 2],
    /// How far the whole figure is laid back about its feet, as a part is pitched about
    /// its joint: a quarter turn back (minus) for someone lying in bed, less while they lie
    /// down or get up. Only the settlements' people lie down; for the player it is 0.
    pub lie: f32,
    /// How the hem of a skirt and the foot of a cloak hang from the going (#214): how far
    /// they swing out to the figure's left (its own x; the roll of what hangs, in
    /// radians), how far they are left trailing behind (pitched back), and how far they
    /// lag a turn of the body (turned about the upright, as `head` is). The wind is added
    /// as they are drawn.
    pub cloth: [f32; 3],
}

impl Pose {
    fn values(&self) -> [f32; 17] {
        let p = self;
        let c = p.cloth;
        [p.leg[0], p.leg[1], p.shin[0], p.shin[1], p.arm[0], p.arm[1], p.fore[0], p.fore[1], p.head, p.lift, p.lean, p.jiggle[0], p.jiggle[1], p.lie, c[0], c[1], c[2]]
    }

    fn from_values(v: [f32; 17]) -> Self {
        Self { leg: [v[0], v[1]], shin: [v[2], v[3]], arm: [v[4], v[5]], fore: [v[6], v[7]], head: v[8], lift: v[9], lean: v[10], jiggle: [v[11], v[12]], lie: v[13], cloth: [v[14], v[15], v[16]] }
    }

    /// Part of the way from this pose to `other`.
    pub fn toward(&self, other: &Pose, t: f32) -> Pose {
        let (a, b) = (self.values(), other.values());
        Pose::from_values(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t))
    }
}

/// What a figure is doing, as far as its limbs are concerned.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Doing {
    /// On the ground, moving at this many metres a second (or standing, at none).
    Afoot(f32),
    Falling,
    Swimming,
    Gliding,
    Sitting,
}

impl Doing {
    /// What the player is doing.
    pub fn of(mode: Mode, on_ground: bool, swimming: bool, speed: f32) -> Self {
        match mode {
            Mode::Glide => Doing::Gliding,
            Mode::Boat => Doing::Sitting,
            Mode::Walk if swimming => Doing::Swimming,
            Mode::Walk if on_ground => Doing::Afoot(speed),
            Mode::Walk => Doing::Falling,
        }
    }
}

/// A figure's movement from moment to moment: where it is in its stride, and the pose
/// it has come to, which follows what it is doing without snapping.
pub struct Gait {
    phase: f32,
    clock: f32,
    pose: Pose,
    /// Which way the body faces, as a camera's yaw.
    pub facing: f32,
    /// The pack and the furled glider, each hung on a spring: how far it is from where
    /// it rests and how fast it is going, in metres and metres a second.
    carried: [(f32, f32); 2],
    /// How fast the body was rising a moment ago, in metres a second, and its lift then.
    rising: f32,
    lifted: f32,
    /// Which way the hem of what hangs from the body faces, and how fast it is turning:
    /// hung on a spring from the body, it lags a turn and swings on past it (#214).
    hem: (f32, f32),
}

/// The springs the pack and the furled glider hang on: how fast each swings (radians a
/// second), how soon it settles (1 would be at once), and how much of a jolt it takes.
const SPRINGS: [(f32, f32, f32); 2] = [(30.0, 0.32, 0.22), (21.0, 0.22, 0.3)];
/// The furthest either is thrown, in metres.
const THROW: f32 = 0.05;
/// The arm that reaches for the furled glider on the back: at the shoulder and the
/// elbow, as the rod leaves the back.
const STOW: (f32, f32) = (-3.5, -1.3);

/// How the hem of what hangs from a figure follows its turning (#214): how fast it swings
/// about the way the body faces (radians a second) and how soon it settles, as the
/// springs above; and the furthest it lags, in radians, past which it is dragged round.
const HEM: (f32, f32) = (7.0, 0.35);
const MOST_LAG: f32 = 0.3;

/// How far the hem facing `hem` lags the body facing `facing`, as a turn about the
/// upright of what hangs (see [`Pose::cloth`]), within [`MOST_LAG`].
pub fn lagging(hem: f32, facing: f32) -> f32 {
    let pi = std::f32::consts::PI;
    ((hem - facing + pi).rem_euclid(2.0 * pi) - pi).clamp(-MOST_LAG, MOST_LAG)
}

/// The hem `(facing, speed)` `dt` seconds on, hung on its spring from a body facing
/// `facing`.
pub fn swung(hem: (f32, f32), facing: f32, dt: f32) -> (f32, f32) {
    let (mut at, mut speed) = hem;
    if !(dt > 0.0) || !at.is_finite() || !speed.is_finite() {
        return if dt > 0.0 { (facing, 0.0) } else { hem };
    }
    // Kept within its furthest lag, nearest the body's own way round.
    at = facing + lagging(at, facing);
    let (swing, settle) = HEM;
    let steps = (dt * 120.0).ceil().clamp(1.0, 60.0) as u32;
    let h = dt / steps as f32;
    for _ in 0..steps {
        speed += (-swing * swing * (at - facing) - 2.0 * settle * swing * speed) * h;
        at += speed * h;
    }
    (facing + lagging(at, facing), speed)
}

/// Metres a second below which a figure is only shuffling, and at which it is running
/// flat out.
const SHUFFLE: f32 = 1.0;
const FLAT_OUT: f32 = 6.9;
/// The arms' turn at the shoulder that puts the hands on the glider's bar (see
/// [`GRIP`]), elbows straight.
const REACH: f32 = -2.63;

/// Where the hands hold the glider, from the feet: ahead and up, in voxels. The arms are
/// five cells from shoulder to the middle of the hand.
pub fn grip() -> (f32, f32) {
    let arm = 5.0 * CELL;
    (-arm * REACH.sin(), 13.5 * CELL - arm * REACH.cos())
}

impl Gait {
    pub fn new(facing: f32) -> Self {
        Self { phase: 0.0, clock: 0.0, pose: Pose::default(), facing, carried: [(0.0, 0.0); 2], rising: 0.0, lifted: 0.0, hem: (facing, 0.0) }
    }

    pub fn pose(&self) -> Pose {
        // The pack rides up and down; the rod, hung by its top, swings like a pendulum.
        let jiggle = [m(self.carried[0].0), self.carried[1].0 * 5.0];
        let c = self.pose.cloth;
        Pose { jiggle, cloth: [c[0], c[1], c[2] + lagging(self.hem.0, self.facing)], ..self.pose }
    }

    /// The pose for `doing` while the glider is being taken from the back or put away:
    /// `swing` of the way from strapped there to overhead. The arm on its side reaches
    /// over the shoulder for it and goes up with it, and the head turns that way.
    fn stowing(&self, doing: Doing, swing: f32) -> Pose {
        // Until the wing is out there is no bar to hang from.
        let hanging = doing == Doing::Gliding;
        let mut p = self.wanted(if hanging { Doing::Falling } else { doing });
        let s = swing.clamp(0.0, 1.0);
        p.arm[1] = STOW.0 + (REACH - STOW.0) * s;
        p.fore[1] = STOW.1 * (1.0 - s);
        p.head = 0.5 * (1.0 - s);
        if hanging {
            p.arm[0] += (REACH - p.arm[0]) * s * s;
            p.fore[0] *= 1.0 - s * s;
        }
        p
    }

    /// The pose `doing` asks for at this moment of the stride.
    fn wanted(&self, doing: Doing) -> Pose {
        let (s, c) = self.phase.sin_cos();
        let breath = (self.clock * 1.7).sin();
        match doing {
            Doing::Afoot(speed) if speed > 0.3 => {
                // From a shuffle through a jog to a run: the legs reach further, the back
                // heel kicks up higher, the elbows bend and pump, the body leans into it.
                let run = ((speed - SHUFFLE) / (FLAT_OUT - SHUFFLE)).clamp(0.0, 1.0);
                let a = (0.45 + 0.4 * run) * (speed / SHUFFLE).min(1.0).sqrt();
                let kick = 1.7 + 0.9 * run;
                let elbow = 0.2 + 1.15 * run;
                Pose {
                    leg: [-s * a, s * a],
                    shin: [c.max(0.0) * a * kick, (-c).max(0.0) * a * kick],
                    arm: [s * a * 0.9, -s * a * 0.9],
                    fore: [-(elbow + 0.3 * (-s).max(0.0)), -(elbow + 0.3 * s.max(0.0))],
                    head: 0.0,
                    // Highest with the legs at full reach, both feet off the ground; lowest
                    // as one leg passes the other.
                    lift: (s.abs() - 0.6) * m(0.05) * (0.4 + run),
                    lean: 0.04 + 0.22 * run,
                    jiggle: [0.0; 2],
                    lie: 0.0,
                    // A skirt's hem swings from side to side once to every two steps, a
                    // quarter of a stride behind the legs, as the weight goes from one foot
                    // to the other; it lifts a little at each footfall, and the faster the
                    // going the further it and a cloak's foot are left behind.
                    cloth: [0.45 * a * c, 0.1 * (speed / SHUFFLE).min(1.0) + 0.3 * run + 0.04 * (2.0 * self.phase).sin(), 0.0],
                }
            }
            Doing::Afoot(_) => Pose {
                arm: [breath * 0.04, -breath * 0.04],
                fore: [-0.08; 2],
                head: (self.clock * 0.55).sin() * 0.25,
                lift: breath * m(0.006),
                ..Default::default()
            },
            Doing::Falling => Pose { leg: [-0.35, 0.2], shin: [0.5, 0.35], arm: [-0.7, -0.5], fore: [-0.5; 2], ..Default::default() },
            Doing::Swimming => {
                let k = (self.clock * 3.0).sin();
                Pose { leg: [k * 0.35, -k * 0.35], shin: [0.3; 2], arm: [-1.2 + k * 0.5, -1.2 - k * 0.5], fore: [-0.4; 2], ..Default::default() }
            }
            // Hanging from the wing's bar by straight arms, legs trailing.
            Doing::Gliding => Pose { leg: [0.45, 0.6], shin: [0.3, 0.2], arm: [REACH; 2], ..Default::default() },
            Doing::Sitting => Pose { leg: [-1.45; 2], shin: [1.45; 2], arm: [-0.5; 2], fore: [-0.7; 2], ..Default::default() },
        }
    }

    /// Moves the figure on by `dt` seconds of `doing`. `stride` is how far it is through
    /// its steps, one to each whole number, a foot coming down as each is reached: the
    /// same count the footsteps are sounded from. It turns to face `heading` (a camera's
    /// yaw) if it has one to turn to, at once if it is `held` there.
    ///
    /// `stow` is how far the furled glider has swung up from the back, while it is on
    /// its way there or back, and `rise` how fast the figure is rising, in metres a
    /// second, which with the stride's own rise and fall shakes what it carries.
    pub fn update(&mut self, doing: Doing, stride: f32, heading: Option<f32>, held: bool, stow: Option<f32>, rise: f32, dt: f32) {
        self.clock += dt;
        // The legs are at full reach, the leading foot landing, as a step is counted.
        self.phase = (std::f32::consts::PI * (stride + 0.5)).rem_euclid(std::f32::consts::TAU);
        let ease = |rate: f32| if dt > 0.0 { 1.0 - (-dt * rate).exp() } else { 1.0 };
        // The stride itself is followed closely, or it would lag the feet's sound; a
        // change of what the figure is doing comes in a little slower.
        let rate = if matches!(doing, Doing::Afoot(v) if v > 0.3) { 30.0 } else { 12.0 };
        let wanted = match stow {
            Some(swing) => self.stowing(doing, swing),
            None => self.wanted(doing),
        };
        self.pose = self.pose.toward(&wanted, ease(if stow.is_some() { 22.0 } else { rate }));
        // What is carried lags the body: each change in how fast the body rises, from a
        // jump, a landing or the stride, is a jolt to it the other way.
        if dt > 0.0 {
            let lift = self.pose.lift / m(1.0);
            let rising = rise + (lift - self.lifted) / dt;
            let jolt = (rising - self.rising).clamp(-9.0, 9.0);
            (self.rising, self.lifted) = (rising, lift);
            let steps = (dt * 240.0).ceil().max(1.0) as u32;
            let h = dt / steps as f32;
            for (k, (swing, settle, give)) in SPRINGS.into_iter().enumerate() {
                let (mut at, mut speed) = self.carried[k];
                speed -= jolt * give;
                for _ in 0..steps {
                    speed += (-swing * swing * at - 2.0 * settle * swing * speed) * h;
                    at += speed * h;
                }
                self.carried[k] = (at.clamp(-THROW, THROW), speed);
            }
        }
        if let Some(heading) = heading {
            let pi = std::f32::consts::PI;
            let turn = (heading - self.facing + pi).rem_euclid(2.0 * pi) - pi;
            self.facing += turn * if held { 1.0 } else { ease(10.0) };
        }
        self.hem = swung(self.hem, self.facing, dt);
    }

    /// A figure caught in mid stride at `speed` metres a second, for a still.
    pub fn striding(facing: f32, speed: f32) -> Self {
        let mut g = Self { phase: 0.9, ..Self::new(facing) };
        g.pose = g.wanted(Doing::Afoot(speed));
        g
    }

    /// A figure `steps` into its stride at `speed` metres a second, for a still: two stills
    /// at different steps show how it moves (#214).
    pub fn striding_at(facing: f32, speed: f32, steps: f32) -> Self {
        let mut g = Self::new(facing);
        g.update(Doing::Afoot(speed), steps, None, false, None, 0.0, 0.0);
        g
    }

    /// A figure standing with its furled glider `swing` of the way up from its back, for
    /// a still.
    pub fn reaching(facing: f32, swing: f32) -> Self {
        let mut g = Self::new(facing);
        g.pose = g.stowing(Doing::Afoot(0.0), swing);
        g
    }

    /// A figure hanging from its glider, for a still.
    pub fn gliding(facing: f32) -> Self {
        let mut g = Self::new(facing);
        g.pose = g.wanted(Doing::Gliding);
        g
    }
}

/// A box of a part: its low corner and size in cells, from the part's joint.
type Piece = ([f32; 3], [f32; 3], Rgb);

pub(crate) fn shade(c: Rgb, by: f32) -> Rgb {
    c.map(|v| (v as f32 * by).round().clamp(0.0, 255.0) as u8)
}

pub(crate) fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|k| (a[k] as f32 + (b[k] as f32 - a[k] as f32) * t).round() as u8)
}

fn linear(c: Rgb) -> [f32; 4] {
    let l = |v: u8| (v as f32 / 255.0).powf(2.2);
    [l(c[0]), l(c[1]), l(c[2]), 1.0]
}

//// Where a figure stands and which way it faces, for setting its parts in the world.
struct Frame {
    /// The feet, from the camera, raised as the pose has them.
    base: Vec3,
    yaw: f32,
    /// One cell of this figure, in voxels.
    cell: f32,
    /// How far the whole figure is laid back about the axis through its feet, as a part
    /// is pitched about its joint: a quarter turn back for someone lying in bed. Only the
    /// settlements' people lie down; for the player it is always 0.
    lie: f32,
}

impl Frame {
    fn new(feet: DVec3, cam: DVec3, facing: f32, lift: f32, cell: f32) -> Self {
        // The figure looks along its own z; a camera at yaw 0 looks along x.
        Frame { base: (feet - cam).as_vec3() + Vec3::Y * lift, yaw: facing - std::f32::consts::FRAC_PI_2, cell, lie: 0.0 }
    }

    /// Boxes of a part hung from `joint` (cells, in the figure's frame), the part turned
    /// by `pitch` about the hips' axis and by `turn` about the upright. Each box is first
    /// rolled by `roll` about the part's own z, for what is slung aslant.
    fn part(&self, out: &mut Vec<ParticleInstance>, joint: Vec3, pitch: f32, turn: f32, roll: f32, pieces: &[Piece]) {
        let yaw = self.yaw;
        let (sp, cp) = pitch.sin_cos();
        let (sy, cy) = (yaw + turn).sin_cos();
        for (lo, size, color) in pieces {
            let (lo, size) = (Vec3::from(*lo), Vec3::from(*size));
            let mut mid = lo + size * 0.5;
            if roll != 0.0 {
                let (sr, cr) = roll.sin_cos();
                mid = Vec3::new(mid.x * cr - mid.y * sr, mid.x * sr + mid.y * cr, mid.z);
            }
            let tipped = Vec3::new(mid.x, mid.y * cp - mid.z * sp, mid.y * sp + mid.z * cp);
            // The joint turns with the body; the part about its joint with its own turn.
            let (by, bx) = yaw.sin_cos();
            let (at, tilt) = if self.lie == 0.0 {
                let at = Vec3::new(joint.x * bx - joint.z * by, joint.y, joint.x * by + joint.z * bx)
                    + Vec3::new(tipped.x * cy - tipped.z * sy, tipped.y, tipped.x * sy + tipped.z * cy);
                (at, pitch)
            } else {
                // Laid back whole about the feet, which is one more pitch of every part about
                // the same axis (a lying figure's head is not turned, so the turn is none).
                let (st, ct) = turn.sin_cos();
                let local = joint + Vec3::new(tipped.x * ct - tipped.z * st, tipped.y, tipped.x * st + tipped.z * ct);
                let (sl, cl) = self.lie.sin_cos();
                let laid = Vec3::new(local.x, local.y * cl - local.z * sl, local.y * sl + local.z * cl);
                (Vec3::new(laid.x * bx - laid.z * by, laid.y, laid.x * by + laid.z * bx), pitch + self.lie)
            };
            out.push(ParticleInstance {
                pos: (self.base + at * self.cell).into(),
                yaw: yaw + turn,
                size: (size * self.cell).into(),
                glow: 0.0,
                color: linear(*color),
                tilt: [tilt, roll],
                dissolve: 0.0,
            });
        }
    }
}

/// Where a joint `down` cells along a limb hung from `joint` at `pitch` has got to.
fn along(joint: Vec3, pitch: f32, down: f32) -> Vec3 {
    joint + Vec3::new(0.0, -down * pitch.cos(), -down * pitch.sin())
}

/// How far one box is drawn inside another where their faces would otherwise lie in one
/// plane and flicker, in cells: too little to see.
const INSET: f32 = 0.03;

/// The hips, the joint the legs hang from and the body leans about.
const HIPS: Vec3 = Vec3::new(0.0, 9.0, 0.0);

/// Where a point of the upper body has got to with the body leaning `lean` from the hips.
fn leaning(p: Vec3, lean: f32) -> Vec3 {
    let (o, (sl, cl)) = (p - HIPS, lean.sin_cos());
    HIPS + Vec3::new(o.x, o.y * cl - o.z * sl, o.y * sl + o.z * cl)
}

/// A tool on the shoulder holds the right arm up to it: the turn at the shoulder and at
/// the elbow that puts the hand before the shoulder, and the haft's own pitch from there
/// up over it.
const SHOULDERED: (f32, f32, f32) = (-0.45, -1.9, -1.06);

/// The pose a figure takes with what it carries: a tool on the shoulder holds the right
/// arm still, a staff the left arm out to it; what hangs from a hand lets it swing.
fn holding(carried: Carried, pose: &Pose) -> Pose {
    let mut p = *pose;
    match carried {
        Carried::Axe | Carried::Hoe | Carried::Rod | Carried::Broom | Carried::Scythe | Carried::Saw => {
            p.arm[0] = SHOULDERED.0;
            p.fore[0] = SHOULDERED.1;
        }
        Carried::Staff | Carried::Crook | Carried::Stick => {
            p.arm[1] = -0.3 + p.arm[1] * 0.3;
            p.fore[1] = -0.55;
        }
        _ => {}
    }
    p
}

impl Garment {
    /// Whether it hangs as a skirt, hiding the thighs.
    pub fn skirted(self) -> bool {
        matches!(self, Garment::Dress | Garment::Robe)
    }

    /// How far it hangs below the hips, in cells.
    fn hem(self) -> f32 {
        match self {
            Garment::Tunic => 0.0,
            Garment::Smock => 3.6,
            Garment::Dress => 6.4,
            Garment::Robe => 8.0,
        }
    }
}

/// How a figure's measures follow from its build: the half width of a leg, the
/// thickness of an arm, and half the depth of the body, in cells.
fn measures(b: &Build) -> (f32, f32, f32) {
    let g = b.girth;
    // The limbs thicken less than the body, and never so far as to meet.
    (g.min(1.0 + (g - 1.0) * 0.5), 1.0 + (g - 1.0) * 0.4, 1.0 + (g - 1.0) * 0.8)
}

/// The colour of the legs below a skirt: stockings, or bare above sandals.
fn shins(look: &Look) -> Rgb {
    if !look.garment.skirted() {
        shade(look.bottom, 0.94)
    } else if matches!(look.footwear, Footwear::Sandals | Footwear::Bare) {
        shade(look.skin, 0.96)
    } else {
        blend(look.boots, [0x5a, 0x52, 0x4a], 0.5)
    }
}

/// Draws a figure standing with its feet at `feet`, for a camera at `cam`. `furled` is
/// the glider carried as a rod: 0 strapped upright to the back beside the pack, up to 1
/// swung overhead to where the wing opens from; None once the wing is out.
pub fn draw(look: &Look, feet: DVec3, facing: f32, pose: &Pose, furled: Option<f32>, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    draw_doing(look, feet, facing, pose, furled, None, false, cam, out);
}

/// Draws someone of the settlements at `task` (#204), as [`draw`] does: in the pose
/// [`task_pose`] gives (or any other), with what the task is done with in their hands
/// rather than on the shoulder, and laid back in bed for [`Task::Lie`], when `feet` is
/// where their soles are and `facing` the way from their head to them.
pub fn draw_at(look: &Look, feet: DVec3, facing: f32, pose: &Pose, task: Task, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    draw_doing(look, feet, facing, pose, None, Some(task), false, cam, out);
}

/// Draws someone of the settlements as [`draw_at`] does, or walking with no task, in a
/// `pose` that already has what they carry in it ([`carrying`]): for a pose eased from
/// one thing to another, which would otherwise have it put in again.
#[allow(clippy::too_many_arguments)]
pub fn draw_posed(look: &Look, feet: DVec3, facing: f32, pose: &Pose, task: Option<Task>, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    draw_doing(look, feet, facing, pose, None, task, true, cam, out);
}

/// The pose as drawn for someone carrying `carried` at `task` (None walking): a tool on
/// the shoulder or a staff in hand holds an arm as [`holding`] has it, unless the task
/// works with it, when the hands go where the task puts them.
pub fn carrying(carried: Carried, task: Option<Task>, pose: &Pose) -> Pose {
    if task.is_some_and(|t| t.in_use(carried)) { *pose } else { holding(carried, pose) }
}

#[allow(clippy::too_many_arguments)]
fn draw_doing(look: &Look, feet: DVec3, facing: f32, pose: &Pose, furled: Option<f32>, task: Option<Task>, posed: bool, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    draw_in(look, feet, facing, pose, furled, task, posed, air(), cam, out);
}

/// As [`draw_doing`], in `air`.
#[allow(clippy::too_many_arguments)]
fn draw_in(look: &Look, feet: DVec3, facing: f32, pose: &Pose, furled: Option<f32>, task: Option<Task>, posed: bool, air: Air, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    // A tool being worked with is in the hands, which go where the task puts them.
    let in_use = task.is_some_and(|t| t.in_use(look.carried));
    let pose = &if in_use || posed { *pose } else { holding(look.carried, pose) };
    let b = look.build;
    let mut frame = Frame::new(feet, cam, facing, pose.lift * b.scale, CELL * b.scale);
    frame.lie = pose.lie;
    let mut part = |joint: Vec3, pitch: f32, turn: f32, pieces: &[Piece]| frame.part(out, joint, pitch, turn, 0.0, pieces);
    let lean = pose.lean + b.stoop;
    let leant = |p: Vec3| leaning(p, lean);
    let hips = HIPS;
    let g = b.girth;
    let (limb, arm, deep) = measures(&b);
    let skirted = look.garment.skirted();
    let shin = shins(look);

    for (k, side) in [-1.0f32, 1.0].into_iter().enumerate() {
        // Thigh, then shin and boot from the knee. Under a skirt the thighs never show,
        // and under a robe the shins neither.
        let hip = Vec3::new(side * g, 9.0, 0.0);
        if !skirted {
            part(hip, pose.leg[k], 0.0, &[([-limb, -4.0, -limb], [2.0 * limb, 4.0, 2.0 * limb], look.bottom)]);
        }
        let knee = along(hip, pose.leg[k], 4.0);
        let (ankle, foot, toe) = match look.footwear {
            Footwear::Boots => (3.0, look.boots, look.boots),
            Footwear::Shoes => (4.0, look.boots, look.boots),
            Footwear::Sandals => (4.0, look.boots, look.skin),
            Footwear::Bare => (4.0, shade(look.skin, 0.93), look.skin),
        };
        let leg: [Piece; 3] = [
            ([-limb, -ankle, -limb], [2.0 * limb, ankle, 2.0 * limb], shin),
            ([-limb, -5.0, -limb], [2.0 * limb, 5.0 - ankle, 2.0 * limb], foot),
            ([-limb, -5.0, limb], [2.0 * limb, 1.0, 1.0], toe),
        ];
        part(knee, pose.leg[k] + pose.shin[k], 0.0, if look.garment == Garment::Robe { &leg[1..] } else { &leg });
        // Upper arm, then forearm and hand from the elbow.
        let shoulder = leant(Vec3::new(side * (2.0 * g + 0.5 * arm), 13.5, 0.0));
        part(shoulder, pose.arm[k], 0.0, &[([-0.5 * arm, -2.5, -arm], [arm, 3.0, 2.0 * arm], look.top)]);
        let elbow = along(shoulder, pose.arm[k], 2.5);
        let sleeve = if look.rolled { shade(look.skin, 0.97) } else { shade(look.top, 0.94) };
        // The forearm is a hair narrower than the upper arm, so that where the two cross at
        // a bent elbow their sides are not in one plane, which flickers between the sleeve
        // and the upper arm as the view moves: the settlements' people's (#204) and the
        // player's own (#214).
        let (w, d) = (0.5 * arm - INSET, arm - INSET);
        part(elbow, pose.arm[k] + pose.fore[k], 0.0, &[([-w, -2.0, -d], [2.0 * w, 2.0, 2.0 * d], sleeve), ([-w, -3.0, -d], [2.0 * w, 1.0, 2.0 * d], look.skin)]);
    }

    let strap = shade(LEATHER, 0.85);
    let mut body: Vec<Piece> = vec![
        ([-2.0 * g, 0.0, -deep], [4.0 * g, 1.0, 2.0 * deep], look.belt),
        ([-2.0 * g, 1.0, -deep], [4.0 * g, 4.0, 2.0 * deep], look.top),
    ];
    if look.scarf {
        body.extend([
            // The scarf, wound about the neck, an end hanging in front.
            ([-2.0 * g, 5.0, -2.0 * deep], [4.0 * g, 1.0, 4.0 * deep], look.accent),
            ([-2.0 * g, 3.0, deep], [1.0, 2.0, 1.0], shade(look.accent, 0.92)),
        ]);
    } else {
        // The neck, between the collar and the head.
        body.push(([-1.0, 5.0, -0.85], [2.0, 1.0, 1.7], look.skin));
    }
    let mut pack: Vec<Piece> = Vec::new();
    if look.pack {
        // No two of these, nor any and the body or scarf, share a face: the bag stands
        // clear below the scarf, its flap overhangs it, the bedroll rides behind the
        // scarf's knot, and the straps stop short of the scarf and clear of its end.
        let back = deep - 1.0;
        pack.extend([
            // Set to one side, leaving room beside it for the furled glider.
            ([-1.75, 1.2, -2.5 - back], [2.75, 2.7, 1.45], LEATHER),
            ([-1.9, 3.9, -2.7 - back], [3.0, 0.6, 1.65], shade(LEATHER, 1.18)),
            ([-1.98, 4.5, -2.95 - back], [3.1, 0.8, 0.85], ROLL),
        ]);
        body.extend([([-0.95, 1.05, deep], [0.45, 3.9, 0.08], strap), ([1.2, 1.05, deep], [0.45, 3.9, 0.08], strap)]);
    }
    // What is worn over the body: none of it on the player, so it comes after. Over the
    // shoulders it stands a little clear of the outside of the arms, whatever their
    // thickness, so that its sides and theirs are never in one plane (#204).
    let wide = 2.0 * g + arm + 0.1;
    let over_deep = (deep + 0.08).max(arm + 0.06);
    match look.layer {
        Layer::Bib => body.push(([-1.3 * g, 1.3, deep], [2.6 * g, 3.5, 0.12], look.over)),
        // On a slight build, whose arms are as deep as the body, it stands clear of their
        // front and back (#204).
        Layer::Waistcoat => body.extend([
            ([-2.0 * g - 0.08, 1.0, -over_deep], [4.0 * g + 0.16, 3.9, 2.0 * over_deep], look.over),
            // The shirt shows down the front between its edges.
            ([-0.45 * g, 1.0, over_deep], [0.9 * g, 3.9, 0.05], look.top),
        ]),
        // Its lower edge a little below the underside of an arm held out level from the
        // shoulder, rather than in line with it.
        Layer::Shawl => body.extend([
            ([-wide, 4.4 - arm, -deep - 0.25], [2.0 * wide, 0.7 + arm, 2.0 * deep + 0.5], look.over),
            // Its point hangs down the back.
            ([-1.4 * g, 1.6, -deep - 0.3], [2.8 * g, 1.9, 0.14], shade(look.over, 0.94)),
        ]),
        // Over the shoulders, the cloak itself hung from behind them.
        Layer::Cloak => body.push(([-wide - 0.05, 4.4, -deep - 0.3], [2.0 * wide + 0.1, 1.0, 2.0 * deep + 0.6], look.over)),
        Layer::None | Layer::Apron => {}
    }
    if look.carried == Carried::Purse {
        body.push(([0.7 * g, -0.9, deep], [0.8, 1.2, 0.55], shade(LEATHER, 0.7)));
    }
    part(hips, lean, 0.0, &body);
    // The pack, riding a little loose on the back.
    part(hips + Vec3::Y * (pose.jiggle[0] / (CELL * b.scale)), lean, 0.0, &pack);

    if let Some(swing) = furled {
        // From the back, by the shoulder, up and over to lie along the wing's middle.
        let t = swing.clamp(0.0, 1.0);
        let e = t * t * (3.0 - 2.0 * t);
        // Behind the scarf, against the side of the pack.
        let on_back = leant(Vec3::new(1.58, 14.0, -2.45));
        let (ahead, up) = grip();
        let overhead = Vec3::new(0.0, up / CELL + 5.6, ahead / CELL + 2.0);
        // Strapped by its top, it swings a little as the figure goes; in the hand it does not.
        let pitch = lean + pose.jiggle[1] * (1.0 - e) + (std::f32::consts::FRAC_PI_2 - lean) * e;
        part(
            on_back.lerp(overhead, e),
            pitch,
            0.0,
            &[
                ([-0.22, -7.0, -0.22], [0.44, 12.0, 0.44], POLE),
                ([-0.4, -6.4, -0.4], [0.8, 9.8, 0.8], FURL),
                ([-0.42, -4.6, -0.42], [0.84, 0.6, 0.84], TIE),
                ([-0.42, 0.6, -0.42], [0.84, 0.6, 0.84], TIE),
            ],
        );
    }

    let eye = blend(look.skin, EYE, 0.7);
    // Hair cropped close shows the skin through it; a shaved head is all scalp.
    let (crown, nape) = match look.cut {
        Hair::Shaved => (blend(look.skin, look.hair, 0.12), blend(look.skin, look.hair, 0.12)),
        Hair::Cropped => (blend(look.hair, look.skin, 0.3), blend(look.hair, look.skin, 0.3)),
        _ => (look.hair, look.hair),
    };
    let mut head: Vec<Piece> = vec![
        ([-1.5, 0.0, -1.5], [3.0, 1.0, 3.0], look.skin),
        ([-1.5, 1.0, -1.5], [3.0, 1.0, 1.0], nape),
        ([-1.5, 1.0, -0.5], [3.0, 1.0, 1.0], look.skin),
        ([-1.5, 1.0, 0.5], [1.0, 1.0, 1.0], eye),
        ([-0.5, 1.0, 0.5], [1.0, 1.0, 1.0], look.skin),
        ([0.5, 1.0, 0.5], [1.0, 1.0, 1.0], eye),
    ];
    if look.cut == Hair::Receding {
        // Bare at the brow, the hair kept further back.
        head.extend([([-1.5, 2.0, -1.5], [3.0, 1.0, 2.0], crown), ([-1.5, 2.0, 0.5], [3.0, 1.0, 1.0], look.skin)]);
    } else {
        head.push(([-1.5, 2.0, -1.5], [3.0, 1.0, 3.0], crown));
    }
    hair(look, &mut head);
    beard(look, &mut head);
    headwear(look, &mut head);
    let hk = b.head;
    for (lo, size, _) in &mut head {
        *lo = lo.map(|v| v * hk);
        *size = size.map(|v| v * hk);
    }
    // A stooping head is lifted to look ahead.
    part(leant(Vec3::new(0.0, 15.0, 0.0)), lean * 0.4 - b.stoop * 0.9, pose.head, &head);

    // A skirt hangs from the hips in two tiers, the lower flared. It goes with both legs,
    // and deepens as the stride opens so they stay inside it; the apron on its front.
    let spread = (pose.leg[0] - pose.leg[1]).abs();
    // What hangs free is swung by the going and the wind (#214); drawn last, as it is
    // rolled aside, which the parts above are not.
    let blow = blown(pose, facing, feet, air);
    let mut hung: [Option<(Vec3, f32, f32, f32, Piece)>; 2] = [None; 2];
    let hem = look.garment.hem();
    let upper = hem.min(4.0);
    let front = deep + 0.15 + spread * 0.3;
    let apron = |top: f32, length: f32, z: f32| ([-1.6 * g, -length, z], [3.2 * g, length + top, 0.12], look.over);
    // Sat on the ground, the thighs lie along it and the skirt with them: whatever side
    // of a tier is turned down is drawn in so that it rests on the ground rather than
    // going into it, and the hem below the knee lies out along the shins if hanging it
    // straight down would put it underground. Stood or sat on a seat, none of this
    // touches it. The ground is as far below the soles as the pose lifts them.
    let ground = -pose.lift / CELL;
    // How deep a tier hung from `joint` at `pitch`, `down` long, may stand out on its
    // lower side, up to `half`.
    let rests = |joint: Vec3, pitch: f32, down: f32, half: f32| {
        let s = pitch.sin().abs();
        if s < 1e-3 { half } else { ((joint.y - down * pitch.cos().max(0.0) - ground) / s).clamp(0.0, half) }
    };
    // Its depth behind and before the line it hangs along: the side toward the way it
    // is pitched is the lower.
    let sides = |joint: Vec3, pitch: f32, down: f32, half: f32| {
        let low = rests(joint, pitch, down, half);
        if pitch < 0.0 { (low, half) } else { (half, low) }
    };
    if hem > 0.0 {
        let cloth = if skirted { look.bottom } else { shade(look.top, 0.97) };
        let swing = (pose.leg[0] + pose.leg[1]) * 0.5;
        // How deep a tier hung from `joint` at `pitch` has to be behind and before the line
        // it hangs along to keep these points of the legs inside it, with the legs' own
        // thickness, so that no knee, thigh or shin comes through it as the stride opens:
        // the cloth stands out from the legs as they swing.
        let room = |joint: Vec3, pitch: f32, pts: &[Vec3]| {
            let (s, c) = pitch.sin_cos();
            let (mut back, mut fore) = (0.0f32, 0.0f32);
            for p in pts {
                let z = (p.z - joint.z) * c - (p.y - joint.y) * s;
                (back, fore) = (back.max(-z), fore.max(z));
            }
            (back + limb + 0.12, fore + limb + 0.12)
        };
        let (thigh, kneed) = (|k: usize| along(hips, pose.leg[k], upper), |k: usize| along(hips, pose.leg[k], 4.0));
        let (b, f) = room(hips, swing, &[thigh(0), thigh(1)]);
        let (back, fore) = sides(hips, swing, upper, front.max(b).max(f));
        let (back, fore) = (back.min(front.max(b)), fore.min(front.max(f)));
        let mut tier = vec![([-2.0 * g - 0.12, -upper, -back], [4.0 * g + 0.24, upper + 0.25, back + fore], cloth)];
        if matches!(look.layer, Layer::Apron | Layer::Bib) {
            tier.push(apron(0.2, upper - 0.2, front.max(f)));
        }
        part(hips, swing, 0.0, &tier);
        if hem > upper {
            let flare = deep + 0.45 + spread * 1.2;
            let (knee, long) = (along(hips, swing, upper), hem - upper);
            // Hung, unless that reaches the ground: then swung out along the legs, as
            // far as it must be to clear it.
            let hung_at = swing * 0.3;
            let need = ((knee.y - ground) / long).clamp(0.0, 1.0).acos();
            let pitch = if need > hung_at.abs() { need.copysign(swing) } else { hung_at };
            let shin = |k: usize| along(kneed(k), pose.leg[k] + pose.shin[k], hem - 4.0);
            let legs = [thigh(0), thigh(1), kneed(0), kneed(1), shin(0), shin(1)];
            // How deep a band of it hung from `joint` at `pitch`, `down` long, is behind and
            // before the line it hangs along.
            let deeps = |joint: Vec3, pitch: f32, down: f32| {
                let (b, f) = room(joint, pitch, &legs);
                let (back, fore) = sides(joint, pitch, down, flare.max(b).max(f));
                (back.min(flare.max(b)), fore.min(flare.max(f)))
            };
            let half = 2.0 * g + 0.3;
            let lower = shade(cloth, 0.96);
            // Hanging free, its hem swings with the going, the turning and the wind (#214),
            // in two bands, the lower swung the further: each stands out on the side it
            // swings from as far as it has swung, so that no leg comes out from under it.
            // Sat, or resting on the ground, it lies as it is.
            let swings = blow != [0.0; 3] && pose.lie == 0.0 && swing.abs() < 0.6 && need <= hung_at.abs();
            if swings {
                let [sway, trail, twist] = blow;
                let top = long * 0.45;
                // A band hung from `joint`, `down` long, rolled aside and turned to lag a
                // turn: it stands out beside as far as its roll takes it, and all round as
                // far as its turn brings a corner in, so that the legs stay inside it.
                let band = |joint: Vec3, pitch: f32, turn: f32, roll: f32, down: f32| {
                    let (back, fore) = deeps(joint, pitch, down);
                    let ends = [joint.x, joint.x + down * roll.sin()];
                    let (left, right) = (ends[0].max(ends[1]).max(0.0), (-ends[0]).max(-ends[1]).max(0.0));
                    let turned = turn.sin().abs();
                    let aside = back.max(fore) * turned;
                    let (back, fore) = (back + half * turned, fore + half * turned);
                    Some((joint, pitch, turn, roll, ([-half - left - aside, -down, -back], [2.0 * (half + aside) + left + right, down + 0.3, back + fore], lower)))
                };
                let (p1, r1, t1) = (pitch + 0.35 * trail, 0.35 * sway, 0.25 * twist);
                hung[0] = band(knee, p1, t1, r1, top);
                let joint = hinge(knee, p1, t1, r1, top);
                hung[1] = band(joint, pitch + trail, 0.5 * twist, sway, long - top);
            } else {
                let (back, fore) = deeps(knee, pitch, long);
                part(knee, pitch, 0.0, &[([-half, -long, -back], [2.0 * half, long + 0.3, back + fore], lower)]);
            }
        }
    } else if matches!(look.layer, Layer::Apron | Layer::Bib) {
        // Over trousers it rides on the leading thigh, which would push through it.
        part(hips, pose.leg[0].min(pose.leg[1]), 0.0, &[apron(0.2, 4.6, limb + 0.05)]);
    }
    if look.layer == Layer::Cloak {
        // Hung from behind the shoulders, it lies along the back and streams out
        // behind as the figure goes.
        let flare = lean.max(0.0) + 0.05 + spread * 0.12;
        let length = 14.3 - 3.2;
        // An arm swung back takes it back with it, rather than going through it.
        let flare = flare.max(pose.arm[0]).max(pose.arm[1]);
        let joint = leant(Vec3::new(0.0, 14.3, -deep - 0.12));
        let colour = shade(look.over, 0.95);
        let (lo, across) = (-wide + 0.75, 2.0 * wide - 1.5);
        if blow == [0.0; 3] || pose.lie != 0.0 {
            part(joint, flare, 0.0, &[([lo, -length, -0.26], [across, length + 0.2, 0.26], colour)]);
        } else {
            // Its lower half hung from the upper, left further behind, swinging aside and
            // lagging a turn (#214); never brought in toward the legs, so that pressed by a
            // wind from behind it only sways.
            let [sway, trail, twist] = blow;
            let top = length * 0.5;
            part(joint, flare, 0.0, &[([lo, -top, -0.26], [across, top + 0.2, 0.26], colour)]);
            let knot = along(joint, flare, top);
            hung[1] = Some((knot, flare + trail.max(0.0) * 1.2 + 0.04, twist * 0.8, sway * 0.8, ([lo, top - length, -0.26], [across, length - top + 0.25, 0.26], shade(colour, 0.97))));
        }
    }

    // What is carried: on the shoulder, in a hand, or slung.
    let hand = |k: usize| {
        let side = [-1.0f32, 1.0][k];
        let elbow = along(leant(Vec3::new(side * (2.0 * g + 0.5 * arm), 13.5, 0.0)), pose.arm[k], 2.5);
        along(elbow, pose.arm[k] + pose.fore[k], 2.5)
    };
    let dark = shade(WOOD, 0.75);
    match look.carried {
        // Worked with: gripped near the end of the haft, in line with the forearm, so it
        // swings as the arms do; the rod held out over the water with its line hanging.
        Carried::Axe | Carried::Hoe | Carried::Broom if in_use => {
            let tool: &[Piece] = match look.carried {
                Carried::Axe => &[([-0.17, -8.0, -0.17], [0.34, 8.8, 0.34], WOOD), ([-0.12, -8.2, -1.5], [0.24, 1.4, 1.45], IRON)],
                Carried::Hoe => &[([-0.15, -11.0, -0.15], [0.3, 12.2, 0.3], WOOD), ([-0.75, -11.2, -1.6], [1.5, 0.35, 1.6], IRON)],
                _ => &[([-0.15, -10.0, -0.15], [0.3, 11.0, 0.3], WOOD), ([-0.8, -11.6, -0.55], [1.6, 1.8, 1.1], BESOM)],
            };
            // The broom's head is held down to the ground before the feet, swept from side
            // to side; the others swing with the forearm.
            let (pitch, turn) = match look.carried {
                Carried::Broom => (-0.5, pose.head),
                _ => (pose.arm[0] + pose.fore[0], 0.0),
            };
            part(hand(0), pitch, turn, tool);
        }
        // The scythe's long haft reaching down before the feet, its blade along the
        // ground, swept from side to side as the broom is (#64).
        Carried::Scythe if in_use => {
            part(hand(0), -0.8, pose.head, &[([-0.17, -14.3, -0.17], [0.34, 15.0, 0.34], WOOD), ([-0.2, -14.6, -0.3], [5.6, 0.3, 0.9], IRON), ([-0.15, -7.0, -0.15], [1.6, 0.34, 0.34], WOOD)]);
        }
        // The pit saw held upright before the body by its handle, the blade hanging down
        // through the log into the pit.
        Carried::Saw if in_use => {
            let h = (hand(0) + hand(1)) * 0.5;
            part(h, 0.0, 0.0, &[([-2.0, -0.2, -0.2], [4.0, 0.4, 0.4], WOOD), ([-0.1, -16.0, -0.7], [0.2, 15.8, 1.4], IRON)]);
        }
        Carried::Rod if in_use => {
            let h = hand(0);
            let pitch = 1.1 + pose.jiggle[1];
            part(h, pitch, 0.0, &[([-0.1, -1.5, -0.1], [0.2, 15.5, 0.2], dark), ([-0.18, -0.5, -0.18], [0.36, 1.4, 0.36], shade(LEATHER, 0.7))]);
            // The line from the tip straight down, to below the feet.
            let tip = along(h, pitch, -14.0);
            part(tip, 0.0, 0.0, &[([-0.04, -tip.y - 3.0, -0.04], [0.08, tip.y + 3.0, 0.08], FLETCH)]);
        }
        // At the udder the pail stands on the ground under it, before the stool.
        _ if task == Some(Task::Milk) => {
            let ground = -pose.lift / CELL;
            part(
                Vec3::new(0.0, ground, deep + 4.0),
                0.0,
                0.0,
                &[([-1.0, 0.0, -1.0], [2.0, 2.2, 2.0], shade(WOOD, 1.08)), ([-1.05, 1.4, -1.05], [2.1, 0.25, 2.1], IRON)],
            );
        }
        Carried::Bucket => {
            part(
                hand(0) + Vec3::new(-0.4, 0.0, 0.0),
                0.0,
                0.0,
                &[([-0.9, -3.2, -0.9], [1.8, 1.9, 1.8], shade(WOOD, 1.08)), ([-0.95, -2.2, -0.95], [1.9, 0.25, 1.9], IRON), ([-0.08, -1.3, -0.08], [0.16, 1.3, 0.16], IRON)],
            );
        }
        Carried::Load => {
            // Split logs across the arms, held to the chest.
            part(
                hips,
                lean,
                0.0,
                &[([-1.8 * g, 1.3, deep + 0.15], [3.6 * g, 1.0, 2.8], WOOD), ([-1.6 * g, 2.3, deep + 0.3], [3.2 * g, 0.9, 2.5], shade(WOOD, 0.82))],
            );
        }
        Carried::Sheaf => {
            // A sheaf of the harvest held upright against the chest, bound at its waist.
            part(hips, lean, 0.0, &[([-1.3 * g, 0.4, deep + 0.15], [2.6 * g, 5.2, 2.2], SHEAF), ([-1.4 * g, 2.4, deep + 0.1], [2.8 * g, 0.5, 2.3], shade(SHEAF, 0.7))]);
        }
        Carried::Block => {
            // A dressed stone held low before the body in both hands.
            part(hips, lean, 0.0, &[([-1.5 * g, 1.0, deep + 0.15], [3.0 * g, 2.0, 2.4], STONE)]);
        }
        Carried::Axe | Carried::Hoe | Carried::Rod | Carried::Broom | Carried::Scythe | Carried::Saw => {
            // Held by the haft before the shoulder, the head behind.
            let tool: &[Piece] = match look.carried {
                Carried::Axe => &[([-0.17, -1.2, -0.17], [0.34, 8.6, 0.34], WOOD), ([-0.12, 6.1, -1.5], [0.24, 1.4, 1.45], IRON)],
                Carried::Hoe => &[([-0.15, -1.5, -0.15], [0.3, 12.5, 0.3], WOOD), ([-0.75, 10.6, -1.6], [1.5, 0.35, 1.6], IRON)],
                Carried::Broom => &[([-0.15, -1.5, -0.15], [0.3, 11.0, 0.3], WOOD), ([-0.8, 9.5, -0.55], [1.6, 1.8, 1.1], BESOM)],
                Carried::Scythe => &[([-0.17, -1.5, -0.17], [0.34, 15.0, 0.34], WOOD), ([-0.2, 13.2, -5.2], [0.3, 0.9, 5.4], IRON)],
                Carried::Saw => &[([-0.1, -1.5, -0.7], [0.2, 14.0, 1.4], IRON), ([-1.5, 12.3, -0.2], [3.0, 0.4, 0.4], WOOD)],
                _ => &[([-0.1, -1.5, -0.1], [0.2, 15.5, 0.2], dark), ([-0.18, 0.5, -0.18], [0.36, 1.4, 0.36], shade(LEATHER, 0.7))],
            };
            part(hand(0), SHOULDERED.2, 0.0, tool);
        }
        Carried::Hammer => {
            // Gripped, so it goes in line with the forearm.
            part(
                hand(0),
                pose.arm[0] + pose.fore[0],
                0.0,
                &[([-0.15, -3.0, -0.15], [0.3, 3.6, 0.3], WOOD), ([-0.3, -3.6, -0.8], [0.6, 0.7, 1.6], IRON)],
            );
        }
        Carried::Basket => {
            // Hung from the left hand by its handle, held out clear of the leg.
            part(
                hand(1) + Vec3::new(0.8, 0.0, 0.0),
                0.0,
                0.0,
                &[
                    ([-0.1, -1.4, -0.1], [0.2, 1.5, 0.2], shade(WICKER, 0.8)),
                    ([-0.85, -3.0, -1.25], [1.7, 1.45, 2.5], WICKER),
                    ([-0.92, -1.62, -1.32], [1.84, 0.22, 2.64], shade(WICKER, 0.8)),
                    ([-0.7, -1.5, -1.05], [1.4, 0.3, 2.1], GREENS),
                ],
            );
        }
        Carried::Smoker | Carried::Jug => {
            let pieces: [Piece; 2] = if look.carried == Carried::Smoker {
                [([-0.5, -2.0, -0.5], [1.0, 1.3, 1.0], TIN), ([-0.22, -0.75, -0.22], [0.44, 0.6, 0.44], shade(TIN, 0.8))]
            } else {
                [([-0.6, -2.3, -0.6], [1.2, 1.6, 1.2], CLAY), ([-0.35, -0.75, -0.35], [0.7, 0.55, 0.7], shade(CLAY, 0.88))]
            };
            part(hand(0) + Vec3::new(-0.6, 0.0, 0.0), 0.0, 0.0, &pieces);
        }
        Carried::Staff | Carried::Crook | Carried::Stick => {
            // Upright from the ground beside the left foot, through the hand.
            let h = hand(1);
            let at = Vec3::new(h.x + 0.2, 0.0, h.z);
            match look.carried {
                Carried::Stick => part(at, 0.0, 0.0, &[([-0.15, 0.0, -0.15], [0.3, h.y + 0.5, 0.3], dark)]),
                Carried::Staff => part(at, 0.0, 0.0, &[([-0.17, 0.0, -0.17], [0.34, 19.0, 0.34], WOOD)]),
                _ => part(
                    at,
                    0.0,
                    0.0,
                    &[
                        ([-0.17, 0.0, -0.17], [0.34, 18.6, 0.34], WOOD),
                        ([-0.17, 18.6, -0.17], [0.34, 0.34, 1.6], WOOD),
                        ([-0.17, 17.4, 1.09], [0.34, 1.2, 0.34], WOOD),
                    ],
                ),
            }
        }
        Carried::Bow => {
            // Slung aslant across the back, the quiver over the other shoulder.
            frame.part(out, leant(Vec3::new(0.0, 11.5, -deep - 0.35)), lean, 0.0, 0.5, &[([-0.15, -6.2, -0.15], [0.3, 12.4, 0.3], dark)]);
            frame.part(
                out,
                leant(Vec3::new(0.9 * g, 12.0, -deep - 0.6)),
                lean,
                0.0,
                -0.35,
                &[([-0.5, -2.6, -0.45], [1.0, 4.4, 0.9], shade(LEATHER, 0.75)), ([-0.4, 1.8, -0.36], [0.8, 0.8, 0.72], FLETCH)],
            );
        }
        Carried::None | Carried::Purse => {}
    }
    if task == Some(Task::Sketch) {
        // The book open on the left hand, its far edge tipped up toward the eyes, reaching
        // in toward the middle of the body; the pencil in the right hand, held to the page.
        let h = hand(1);
        frame.part(out, h, -0.7, 0.0, 0.0, &[([-4.0, -0.35, -1.2], [4.0, 0.22, 2.6], shade(LEATHER, 0.8)), ([-3.9, -0.13, -1.1], [3.8, 0.1, 2.4], PAGE)]);
        frame.part(out, hand(0), pose.arm[0] + pose.fore[0], 0.0, 0.0, &[([-0.08, -1.3, -0.08], [0.16, 1.1, 0.16], shade(WOOD, 0.6))]);
    }
    for (joint, pitch, turn, roll, piece) in hung.into_iter().flatten() {
        frame.part(out, joint, pitch, turn, roll, &[piece]);
    }
}

/// Where the foot of a part `down` cells long hung from `joint` comes to, pitched, turned
/// and rolled as [`Frame::part`] has it.
fn hinge(joint: Vec3, pitch: f32, turn: f32, roll: f32, down: f32) -> Vec3 {
    let (sr, cr) = roll.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (st, ct) = turn.sin_cos();
    let p = Vec3::new(down * sr, -down * cr, 0.0);
    let p = Vec3::new(p.x, p.y * cp, p.y * sp);
    joint + Vec3::new(p.x * ct - p.z * st, p.y, p.x * st + p.z * ct)
}

/// The wind that blows the figures' clothes, along the world's x and z, and the clock its
/// gusts go by, as set for the frame (#214).
static AIR: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// Sets the wind the figures' clothes are blown by from now on (the particles' wind, as
/// `particles::Wind::vector` has it), and the clock they flutter by, in seconds.
pub fn set_air(wind: Vec3, clock: f32) {
    let v = [wind.x, wind.z, clock].map(|v| if v.is_finite() { v } else { 0.0 });
    for (a, v) in AIR.iter().zip(v) {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// The wind and the clock last set.
fn air() -> Air {
    let [x, z, t]: [f32; 3] = std::array::from_fn(|k| f32::from_bits(AIR[k].load(Ordering::Relaxed)));
    Air { wind: Vec2::new(x, z), clock: t }
}

/// The wind on the figures, along the world's x and z, and the clock it gusts by.
#[derive(Clone, Copy, Default, Debug)]
struct Air {
    wind: Vec2,
    clock: f32,
}

/// How what hangs from a figure in `pose` facing `facing` with its feet at `feet` swings
/// in `air` (see [`Pose::cloth`]): the going's own swing, with a wind across blowing it
/// aside, a wind ahead holding it back and one behind bringing it forward, and in any
/// wind a flutter, each figure in its own time.
fn blown(pose: &Pose, facing: f32, feet: DVec3, air: Air) -> [f32; 3] {
    let (s, c) = facing.sin_cos();
    // The figure's left (its own x) and ahead (its own z), along the world's x and z.
    let (left, ahead) = (Vec2::new(s, -c), Vec2::new(c, s));
    let strength = air.wind.length().min(9.0);
    let own = (feet.x * 0.37 + feet.z * 0.61).rem_euclid(std::f64::consts::TAU) as f32;
    let flutter = strength * (0.03 * (air.clock * 6.3 + own).sin() + 0.015 * (air.clock * 11.7 + 2.0 * own).sin());
    let [sway, trail, twist] = pose.cloth;
    [
        (sway + 0.08 * air.wind.dot(left) + flutter).clamp(-0.4, 0.4),
        (trail - 0.08 * air.wind.dot(ahead) + 0.4 * flutter.abs()).clamp(-0.3, 0.6),
        twist.clamp(-MOST_LAG, MOST_LAG),
    ]
}

/// The pages of a sketchbook.
const PAGE: Rgb = [0xe8, 0xe0, 0xc8];

/// What of the hair shows beyond the head's own three layers: what hangs down the back,
/// a plait, a bun or a knot. None of it shows from under a hood or a scarf.
fn hair(look: &Look, head: &mut Vec<Piece>) {
    if look.headwear.covers() {
        return;
    }
    let hair = look.hair;
    match look.cut {
        Hair::Shoulder | Hair::Long => {
            let low = if look.cut == Hair::Long { -4.4 } else { -1.4 };
            head.extend([
                ([-1.62, low, -1.76], [3.24, 3.1 - low, 0.34], hair),
                // Over the ears, framing the face.
                ([-1.64, -0.6, -1.45], [0.14, 3.65, 1.95], hair),
                ([1.5, -0.6, -1.45], [0.14, 3.65, 1.95], hair),
            ]);
        }
        Hair::Plaited => head.extend([
            ([-0.38, -4.6, -1.95], [0.76, 5.0, 0.6], hair),
            ([-0.46, -4.9, -2.0], [0.92, 0.45, 0.7], look.accent),
        ]),
        Hair::Bun => head.push(([-0.8, 1.7, -2.35], [1.6, 1.5, 0.9], hair)),
        // A hat sits on it, so it shows only bare-headed.
        Hair::TopKnot if look.headwear == Headwear::None => head.push(([-0.6, 3.0, -0.7], [1.2, 1.0, 1.2], hair)),
        _ => {}
    }
}

/// A moustache, alone or over a beard.
fn beard(look: &Look, head: &mut Vec<Piece>) {
    let low = match look.beard {
        Beard::None => return,
        Beard::Moustache => None,
        Beard::Short => Some(-0.25),
        Beard::Full => Some(-1.15),
    };
    if let Some(low) = low {
        head.push(([-1.56, low, -0.35], [3.12, 0.72 - low, 1.95], look.hair));
    }
    head.push(([-1.0, 0.62, 1.5], [2.0, 0.36, 0.14], look.hair));
}

fn headwear(look: &Look, head: &mut Vec<Piece>) {
    let hat = look.hat;
    let rim = shade(hat, 0.9);
    match look.headwear {
        Headwear::None => {}
        Headwear::StrawHat | Headwear::Veil => {
            head.extend([([-1.6, 2.5, -1.6], [3.2, 1.25, 3.2], hat), ([-2.7, 2.55, -2.7], [5.4, 0.2, 5.4], rim)]);
            if look.headwear == Headwear::Veil {
                head.push(([-1.85, -0.7, -1.85], [3.7, 3.25, 3.7], VEIL));
            }
        }
        Headwear::Cap => head.extend([([-1.6, 2.45, -1.6], [3.2, 0.8, 3.2], hat), ([-1.45, 2.45, 1.6], [2.9, 0.18, 1.0], rim)]),
        Headwear::Hood => head.extend([
            ([-1.75, 2.6, -1.75], [3.5, 0.6, 3.4], hat),
            ([-1.75, -0.6, -1.75], [3.5, 3.2, 0.45], hat),
            ([-1.75, -0.6, -1.3], [0.3, 3.2, 2.85], rim),
            ([1.45, -0.6, -1.3], [0.3, 3.2, 2.85], rim),
        ]),
        Headwear::Headscarf => head.extend([
            ([-1.65, 2.35, -1.7], [3.3, 0.85, 3.25], hat),
            ([-1.65, -0.5, -1.75], [3.3, 2.9, 0.48], rim),
        ]),
        Headwear::Wrap => head.extend([([-1.7, 1.95, -1.7], [3.4, 1.4, 3.4], hat), ([-1.25, 3.35, -1.25], [2.5, 0.45, 2.5], rim)]),
        Headwear::FurHat => head.extend([
            ([-1.85, 2.2, -1.85], [3.7, 1.7, 3.7], hat),
            ([-1.95, 0.5, -1.0], [0.3, 1.8, 2.0], rim),
            ([1.65, 0.5, -1.0], [0.3, 1.8, 2.0], rim),
        ]),
        Headwear::Souwester => head.extend([([-1.6, 2.4, -1.6], [3.2, 1.0, 3.2], hat), ([-2.2, 2.35, -2.8], [4.4, 0.2, 4.6], rim)]),
    }
}

/// A figure far off, in eight boxes or fewer, coloured as the near one: the legs, the
/// body and arms, the head and what is on it, and the skirt, cloak or pack, whichever
/// shows most from a distance.
pub fn draw_far(look: &Look, feet: DVec3, facing: f32, pose: &Pose, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    draw_far_posed(look, feet, facing, &holding(look.carried, pose), cam, out);
}

/// Draws a figure far off as [`draw_far`] does, in a pose that already has what is
/// carried in it ([`carrying`]).
pub fn draw_far_posed(look: &Look, feet: DVec3, facing: f32, pose: &Pose, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    let b = look.build;
    let frame = Frame::new(feet, cam, facing, pose.lift * b.scale, CELL * b.scale);
    let mut part = |joint: Vec3, pitch: f32, pieces: &[Piece]| frame.part(out, joint, pitch, 0.0, 0.0, pieces);
    let lean = pose.lean + b.stoop;
    let g = b.girth;
    let (limb, arm, deep) = measures(&b);
    let legs = if look.garment.skirted() { shins(look) } else { look.bottom };
    for (k, side) in [-1.0f32, 1.0].into_iter().enumerate() {
        part(Vec3::new(side * g, 9.0, 0.0), pose.leg[k], &[([-limb, -9.0, -limb], [2.0 * limb, 9.0, 2.0 * limb], legs)]);
        let shoulder = leaning(Vec3::new(side * (2.0 * g + 0.5 * arm), 13.5, 0.0), lean);
        part(shoulder, pose.arm[k], &[([-0.5 * arm, -5.0, -arm], [arm, 5.5, 2.0 * arm], look.top)]);
    }
    part(HIPS, lean, &[([-2.0 * g, 0.0, -deep], [4.0 * g, 6.0, 2.0 * deep], look.top)]);
    let hk = b.head;
    let crown = match look.headwear {
        Headwear::None => ([-1.55, 2.0, -1.55], [3.1, 1.05, 3.1], look.hair),
        Headwear::StrawHat | Headwear::Veil => ([-2.6, 2.5, -2.6], [5.2, 0.9, 5.2], look.hat),
        _ => ([-1.7, 1.9, -1.7], [3.4, 1.5, 3.4], look.hat),
    };
    let head = [([-1.5, 0.0, -1.5], [3.0, 2.0, 3.0], look.skin), crown].map(|(lo, size, c)| (lo.map(|v| v * hk), size.map(|v| v * hk), c));
    part(leaning(Vec3::new(0.0, 15.0, 0.0), lean), lean * 0.4 - b.stoop * 0.9, &head);
    let spread = (pose.leg[0] - pose.leg[1]).abs();
    let hem = look.garment.hem();
    if hem > 0.0 {
        let front = deep + 0.3 + spread * 0.8;
        let cloth = if look.garment.skirted() { look.bottom } else { look.top };
        part(HIPS, (pose.leg[0] + pose.leg[1]) * 0.5, &[([-2.0 * g - 0.2, -hem, -front], [4.0 * g + 0.4, hem + 0.3, 2.0 * front], cloth)]);
    } else if look.layer == Layer::Cloak {
        let flare = lean.max(0.0) + 0.05 + spread * 0.12;
        part(leaning(Vec3::new(0.0, 14.3, -deep - 0.12), lean), flare, &[([-2.0 * g - 0.3, -11.1, -0.3], [4.0 * g + 0.6, 11.3, 0.3], look.over)]);
    } else if look.pack {
        part(HIPS, lean, &[([-1.75, 1.2, -2.5 - (deep - 1.0)], [3.0, 4.1, 1.5], LEATHER)]);
    }
}

/// What someone of the settlements is busy at (#204): the pose it holds them in, and
/// what is in their hands for it. The player is never drawn at any of them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Task {
    /// At ease, looking about.
    Stand,
    /// An axe swung up overhead and down onto the block.
    Chop,
    /// A hoe worked into a garden bed.
    Hoe,
    /// A hammer on the anvil, the other hand holding the work in tongs.
    Hammer,
    /// A rod held out over the water.
    Fish,
    /// Firewood held in both arms.
    Carry,
    /// A pail of water in the hand.
    Fetch,
    /// A besom swept from side to side before the feet.
    Sweep,
    /// On a seat a stool high (see [`SEAT`]).
    Sit,
    /// On the ground, legs out before them, leaning back on their hands.
    SitLow,
    /// Talking with someone, a hand going as they speak.
    Talk,
    /// Bent to a hive or a rack, hands busy at it.
    Tend,
    /// On their back in bed.
    Lie,
    /// At the oars of a boat, facing its stern, pulling (#205). Sat as the player sits in
    /// a boat: the hips as high over `feet` as standing, so `feet` is set that far below
    /// the thwart.
    Row,
    /// On a seat a stool high, a sketchbook held up in the left hand and the right at work
    /// on it (#205).
    Sketch,
    // Out at work in the land (#64, #206).
    /// Seed flung out in an arc from a basket on the left arm, a handful at a time.
    Sow,
    /// Grain scattered for the hens from a basket, as seed is sown.
    Feed,
    /// A scythe swung low from side to side through the standing crop.
    Reap,
    /// Stood on the log over the saw pit, the long saw worked up and down.
    Saw,
    /// On a stool beside a cow or a goat, bent to it, the pail on the ground below.
    Milk,
    /// A sheaf of the harvest held to the chest.
    Sheaves,
    /// A dressed stone from the quarry held before the body.
    Stone,
}

/// How high a seat is, in metres: a stool's, and about a bench's.
pub const SEAT: f32 = 0.5;

impl Task {
    #[cfg(test)]
    pub const ALL: [Task; 22] = [
        Task::Stand,
        Task::Chop,
        Task::Hoe,
        Task::Hammer,
        Task::Fish,
        Task::Carry,
        Task::Fetch,
        Task::Sweep,
        Task::Sit,
        Task::SitLow,
        Task::Talk,
        Task::Tend,
        Task::Lie,
        Task::Row,
        Task::Sketch,
        Task::Sow,
        Task::Feed,
        Task::Reap,
        Task::Saw,
        Task::Milk,
        Task::Sheaves,
        Task::Stone,
    ];

    /// The task of this name, as it is written in the code (`sit`, `sitlow`, `lie`), for
    /// the command line.
    pub fn named(word: &str) -> Option<Task> {
        use Task::*;
        [Stand, Chop, Hoe, Hammer, Fish, Carry, Fetch, Sweep, Sit, SitLow, Talk, Tend, Lie, Row, Sketch, Sow, Feed, Reap, Saw, Milk, Sheaves, Stone]
            .into_iter()
            .find(|t| format!("{t:?}").eq_ignore_ascii_case(word))
    }

    /// What it is, in words, for logs and the console.
    pub fn word(self) -> &'static str {
        match self {
            Task::Stand => "standing",
            Task::Chop => "chopping",
            Task::Hoe => "hoeing",
            Task::Hammer => "hammering",
            Task::Fish => "fishing",
            Task::Carry => "carrying wood",
            Task::Fetch => "fetching water",
            Task::Sweep => "sweeping",
            Task::Sit => "sitting",
            Task::SitLow => "sitting on the ground",
            Task::Talk => "talking",
            Task::Tend => "tending",
            Task::Lie => "asleep",
            Task::Row => "rowing",
            Task::Sketch => "sketching",
            Task::Sow => "sowing",
            Task::Feed => "feeding the hens",
            Task::Reap => "reaping",
            Task::Saw => "sawing",
            Task::Milk => "milking",
            Task::Sheaves => "carrying sheaves",
            Task::Stone => "carrying stone",
        }
    }

    /// What it is done with, for someone who would otherwise carry `own`; their own
    /// thing where the task needs nothing in particular, and nothing on the shoulder to
    /// sit or lie down with.
    pub fn carried(self, own: Carried) -> Carried {
        match self {
            Task::Chop => Carried::Axe,
            Task::Hoe => Carried::Hoe,
            Task::Hammer => Carried::Hammer,
            Task::Fish => Carried::Rod,
            Task::Carry => Carried::Load,
            Task::Fetch => Carried::Bucket,
            Task::Sweep => Carried::Broom,
            Task::Tend if own == Carried::Smoker => own,
            Task::Tend | Task::Sit | Task::SitLow | Task::Lie => match own {
                Carried::Purse | Carried::Bow => own,
                _ => Carried::None,
            },
            Task::Stand | Task::Talk => own,
            // Both hands are busy: with the oars, and with the book and the pencil; at the
            // udder, the pail standing on the ground (see `draw_doing`).
            Task::Row | Task::Sketch | Task::Milk => match own {
                Carried::Purse | Carried::Bow => own,
                _ => Carried::None,
            },
            Task::Sow | Task::Feed => Carried::Basket,
            Task::Reap => Carried::Scythe,
            Task::Saw => Carried::Saw,
            Task::Sheaves => Carried::Sheaf,
            Task::Stone => Carried::Block,
        }
    }

    /// What is carried away from it, walking: what was worked with, the load, or the
    /// milk in its pail.
    pub fn carried_off(self, own: Carried) -> Carried {
        match self {
            Task::Fetch | Task::Milk => Carried::Bucket,
            Task::Carry => Carried::Load,
            Task::Sheaves => Carried::Sheaf,
            Task::Stone => Carried::Block,
            Task::Reap => Carried::Scythe,
            Task::Saw => Carried::Saw,
            _ => own,
        }
    }

    /// Whether `carried` is being worked with, and so held in the hands.
    fn in_use(self, carried: Carried) -> bool {
        matches!(
            (self, carried),
            (Task::Chop, Carried::Axe) | (Task::Hoe, Carried::Hoe) | (Task::Fish, Carried::Rod) | (Task::Sweep, Carried::Broom) | (Task::Reap, Carried::Scythe) | (Task::Saw, Carried::Saw)
        )
    }
}

/// The pose for `task` at `clock` seconds, for someone of `build`; `phase` (0 to 1) puts
/// each person at their own point of the work, so that two at it are not in step.
pub fn task_pose(task: Task, build: &Build, clock: f32, phase: f32) -> Pose {
    let tau = std::f32::consts::TAU;
    let wave = |rate: f32, k: f32| (clock * rate + (phase + k) * tau).sin();
    // How far through a stroke: up slowly, then down fast.
    let stroke = |rate: f32, high: f32, low: f32| {
        let u = (clock * rate + phase).rem_euclid(1.0);
        if u < 0.62 {
            let s = u / 0.62;
            low + (high - low) * s * s * (3.0 - 2.0 * s)
        } else {
            let s = (u - 0.62) / 0.38;
            high + (low - high) * s * s
        }
    };
    // Seated with the hips at `height` metres above the soles.
    let seated = |height: f32| m(height) / build.scale - 9.0 * CELL;
    let breath = wave(1.7, 0.0);
    match task {
        Task::Stand => Pose { arm: [breath * 0.04, -breath * 0.04], fore: [-0.1; 2], head: wave(0.45, 0.3) * 0.3, lift: breath * m(0.006), ..Default::default() },
        Task::Chop => {
            let a = stroke(0.75, -2.9, -1.05);
            Pose { leg: [-0.18, 0.18], arm: [a; 2], fore: [-0.25; 2], lean: 0.12 + 0.18 * ((a + 2.9) / 1.85), ..Default::default() }
        }
        Task::Hoe => {
            let a = stroke(0.5, -1.7, -0.55);
            Pose { leg: [-0.25, 0.15], shin: [0.15; 2], arm: [a, a + 0.15], fore: [-0.3; 2], lean: 0.3, ..Default::default() }
        }
        Task::Hammer => {
            let a = stroke(1.3, -1.95, -0.7);
            Pose { leg: [-0.12, 0.12], arm: [a, -0.75], fore: [-0.8, -0.7], lean: 0.15, ..Default::default() }
        }
        Task::Fish => Pose { arm: [-0.95, -0.85], fore: [-0.35, -0.45], lean: 0.05, jiggle: [0.0, wave(0.6, 0.0) * 0.04], ..Default::default() },
        Task::Carry => Pose { arm: [-0.75; 2], fore: [-0.95; 2], lean: -0.04, lift: breath * m(0.006), ..Default::default() },
        Task::Fetch => Pose { arm: [0.04, -0.12], fore: [0.0, -0.2], lean: 0.03, ..Default::default() },
        Task::Sweep => {
            let s = wave(0.9, 0.0);
            Pose { leg: [-0.2, 0.15], arm: [-0.7 + 0.12 * s, -0.5 - 0.12 * s], fore: [-0.35, -0.55], head: s * 0.4, lean: 0.22, ..Default::default() }
        }
        Task::Sit => {
            // Hands in the lap, working at something now and then.
            let busy = wave(1.1, 0.5).max(0.0) * 0.25;
            Pose { leg: [-1.5; 2], shin: [1.5; 2], arm: [-0.55; 2], fore: [-0.7 - busy, -0.7 + busy * 0.5], head: wave(0.3, 0.2) * 0.25, lift: seated(SEAT), ..Default::default() }
        }
        Task::SitLow => Pose { leg: [-1.5, -1.4], shin: [0.1, 0.3], arm: [0.35; 2], fore: [-0.05; 2], head: wave(0.35, 0.1) * 0.3, lean: -0.2, lift: seated(0.1), ..Default::default() },
        Task::Talk => {
            let say = wave(2.2, 0.0).max(0.0);
            Pose { arm: [-0.3 - 0.4 * say, 0.02], fore: [-0.9 - 0.35 * say, -0.15], head: wave(0.8, 0.4) * 0.12, lift: breath * m(0.006), ..Default::default() }
        }
        Task::Tend => {
            let w = wave(0.8, 0.0);
            Pose { leg: [-0.25, 0.2], shin: [0.3, 0.3], arm: [-1.0 + 0.12 * w, -0.85 - 0.1 * w], fore: [-0.55, -0.75], lean: 0.45, ..Default::default() }
        }
        // Flat, the arms along the sides, breathing; a cell up off the mattress.
        Task::Lie => Pose { arm: [0.05; 2], fore: [-0.25; 2], lift: CELL + breath * m(0.008), lie: -std::f32::consts::FRAC_PI_2, ..Default::default() },
        Task::Row => {
            // In time with the oars (`wave` at the rate a boat's oars swing, the phase
            // given as 0): reaching out toward the stern with the body forward as the
            // blades swing to the bow, then pulling the handles in to the chest, leaning
            // back, as they come aft.
            let s = wave(2.4, 0.0);
            Pose { leg: [-1.4; 2], shin: [1.25; 2], arm: [-0.9 - 0.4 * s; 2], fore: [-0.85 + 0.75 * s; 2], lean: 0.05 + 0.3 * s, ..Default::default() }
        }
        Task::Sketch => {
            // The book held up before the chest, the pencil hand moving over it, the head
            // still; the knees up a little, as on a stool lower than a bench.
            let w = wave(1.6, 0.0);
            Pose {
                leg: [-1.72; 2],
                shin: [1.72; 2],
                arm: [-0.75 + 0.06 * w, -0.85],
                fore: [-1.05 - 0.12 * w, -1.25],
                lean: 0.12,
                lift: seated(SEAT),
                ..Default::default()
            }
        }
        Task::Sow | Task::Feed => {
            // The right hand dips into the basket on the left arm and flings its handful
            // out in an arc, the head following it; grain for hens is thrown lower.
            let s = stroke(0.55, 1.0, 0.0);
            let low = if task == Task::Feed { 0.25 } else { 0.0 };
            Pose {
                leg: [-0.15, 0.12],
                arm: [-0.35 - 0.75 * s + low, -0.35],
                fore: [-1.3 + 0.9 * s, -1.1],
                head: (s - 0.5) * 0.5,
                lean: 0.06 + low * 0.6,
                ..Default::default()
            }
        }
        Task::Reap => {
            // The scythe swung through the crop from right to left at the height of the
            // stubble, the body turning with it.
            let s = wave(0.5, 0.0);
            Pose { leg: [-0.3, 0.2], shin: [0.2, 0.1], arm: [-0.8 + 0.1 * s, -0.6 - 0.1 * s], fore: [-0.5, -0.75], head: s * 0.65, lean: 0.3, ..Default::default() }
        }
        Task::Saw => {
            // Both hands on the handle before the chest, worked up and down.
            let s = wave(1.1, 0.0);
            Pose { leg: [-0.12, 0.12], arm: [-0.65 + 0.3 * s; 2], fore: [-1.15 - 0.3 * s; 2], lean: 0.12 + 0.06 * s, ..Default::default() }
        }
        Task::Milk => {
            // Bent to the udder from a stool, the hands drawing in turn.
            let w = wave(1.6, 0.0);
            Pose { leg: [-1.5; 2], shin: [1.4; 2], arm: [-0.95 + 0.12 * w, -0.95 - 0.12 * w], fore: [-0.45; 2], lean: 0.5, lift: seated(SEAT), ..Default::default() }
        }
        Task::Sheaves => Pose { arm: [-0.7; 2], fore: [-1.0; 2], lean: -0.05, lift: breath * m(0.006), ..Default::default() },
        Task::Stone => Pose { arm: [-0.45; 2], fore: [-0.75; 2], lean: -0.1, lift: breath * m(0.006), ..Default::default() },
    }
}

/// How long someone of `build` is from heel to crown lying down, in voxels: how far their
/// feet are from their head in bed.
pub fn lying_length(build: &Build) -> f32 {
    m(build.metres())
}

/// How far a sole may go below the ground the feet stand on, in cells, before a pose is
/// bent at the knee to keep it up: more than any task or stride ever puts it, so that
/// only a pose part of the way between two is changed.
const SOLE_GIVE: f32 = 0.3;

/// The turn of the thigh and of the knee that put the sole of a leg at `z` cells ahead of
/// its hip and `y` above it, the knee bent forward; or as near as the leg reaches.
fn reach(z: f32, y: f32) -> (f32, f32) {
    // Four cells from the hip to the knee, five from there to the sole.
    let d = z.hypot(y).clamp(1.01, 9.0);
    let aim = (-z).atan2(-y);
    let bend = ((16.0 + d * d - 25.0) / (8.0 * d)).clamp(-1.0, 1.0).acos();
    let knee = ((41.0 - d * d) / 40.0).clamp(-1.0, 1.0).acos();
    (aim - bend, std::f32::consts::PI - knee)
}

/// `pose`, its knees bent where a sole would go into the ground: for someone part of the
/// way from standing to sitting, whose hips come down before the legs have come forward.
pub fn planted(pose: &Pose) -> Pose {
    let mut p = *pose;
    if p.lie != 0.0 {
        return p;
    }
    let hip = 9.0 + p.lift / CELL;
    for k in 0..2 {
        let (l, s) = (p.leg[k], p.leg[k] + p.shin[k]);
        let z = -4.0 * l.sin() - 5.0 * s.sin();
        let y = hip - 4.0 * l.cos() - 5.0 * s.cos();
        if y < -SOLE_GIVE {
            (p.leg[k], p.shin[k]) = reach(z, -SOLE_GIVE - hip);
        }
    }
    p
}

/// Where someone of `build` facing `facing` stands, from where they sit at `task`, when
/// they are `into` of the way down into it (0 stood, 1 sat): before the seat, where
/// their feet will be, so that they sit back onto it rather than down through it.
pub fn before_seat(task: Task, build: &Build, facing: f32, into: f32) -> DVec3 {
    let ahead = match task {
        Task::Sit | Task::Sketch | Task::Milk | Task::SitLow => 4.0 * CELL * build.scale * (1.0 - into.clamp(0.0, 1.0)),
        _ => 0.0,
    };
    DVec3::new(facing.cos() as f64, 0.0, facing.sin() as f64) * ahead as f64
}

/// Someone of `build` lying down in bed, `u` of the way (0 stood at the head of the bed,
/// as they came to it, 1 abed as [`task_pose`] has them `lying`), their soles abed at
/// `soles` and `facing` the way from the head to them: two steps down the bed, sitting
/// down on it with the knees up, the legs put out along it, then lying back. Where the
/// feet are drawn and the pose; `stood` is how they stand.
pub fn into_bed(build: &Build, soles: DVec3, facing: f32, u: f32, stood: &Pose, lying: &Pose) -> (DVec3, Pose) {
    use std::f32::consts::{FRAC_PI_2, PI};
    let smooth = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    // How far through it sitting down ends, and putting the legs out.
    const SAT: f32 = 0.45;
    const OUT: f32 = 0.65;
    let u = u.clamp(0.0, 1.0);
    let (up, down) = (stood.lift / CELL, lying.lift / CELL);
    // Everything in cells, ahead along the bed from the soles abed and up from the floor.
    let head_end = -0.92 * (CELLS - 3.0 + 3.0 * build.head);
    let abed = Vec2::new(-9.0, down);
    let body = stood.toward(lying, smooth(u));
    let mut pose = Pose { arm: body.arm, fore: body.fore, head: body.head, ..*lying };
    let feet = if u < OUT {
        let (hip, foot, lift, lean) = if u < SAT {
            let s = u / SAT;
            let e = smooth(s);
            let hip = Vec2::new(head_end, 9.0 + up).lerp(abed, e);
            // One foot and then the other, each lifted as it goes.
            let foot = |k: f32| {
                let t = smooth((s - 0.4 * k) / 0.6);
                Vec2::new(head_end, up.min(0.0)).lerp(Vec2::new(-5.0, 0.0), t) + Vec2::Y * 1.5 * (PI * t).sin()
            };
            (hip, [foot(0.0), foot(1.0)], up + (down - up) * e, 0.4 * (PI * s).sin())
        } else {
            let t = smooth((u - SAT) / (OUT - SAT));
            let foot = Vec2::new(-5.0, 0.0).lerp(Vec2::new(0.0, down), t);
            (abed, [foot; 2], down, 0.0)
        };
        for k in 0..2 {
            let to = foot[k] - hip;
            (pose.leg[k], pose.shin[k]) = reach(to.x, to.y);
        }
        (pose.lift, pose.lean, pose.lie) = (lift * CELL, lean, 0.0);
        Vec2::new(hip.x, hip.y - 9.0 - lift)
    } else {
        // Lying back about the hips, the legs kept along the bed.
        let lie = -FRAC_PI_2 * smooth((u - OUT) / (1.0 - OUT));
        (pose.leg, pose.shin, pose.lie) = ([-(FRAC_PI_2 + lie); 2], [0.0; 2], lie);
        Vec2::new(-9.0 - 9.0 * lie.sin(), -9.0 * lie.cos())
    };
    let c = (CELL * build.scale) as f64;
    let (s, k) = facing.sin_cos();
    (soles + DVec3::new(k as f64 * feet.x as f64, feet.y as f64, s as f64 * feet.x as f64) * c, pose)
}

/// A stool set under someone sitting where there is no seat of their own, outside their
/// door or in a yard, with its middle at `at` (the floor beneath it), its seat [`SEAT`]
/// high. Three boxes.
pub fn draw_stool(at: DVec3, facing: f32, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    let frame = Frame::new(at, cam, facing, 0.0, m(0.1));
    let top = SEAT * 10.0;
    frame.part(
        out,
        Vec3::ZERO,
        0.0,
        0.0,
        0.0,
        &[
            ([-1.6, top - 0.5, -1.6], [3.2, 0.5, 3.2], shade(WOOD, 0.92)),
            ([-1.4, 0.0, -1.4], [0.6, top - 0.5, 2.8], shade(WOOD, 0.8)),
            ([0.8, 0.0, -1.4], [0.6, top - 0.5, 2.8], shade(WOOD, 0.8)),
        ],
    );
}

/// How near a figure is drawn whole, and how far it is drawn at all, in metres. Beyond,
/// a settlement's people are only its lit windows.
pub const NEAR: f32 = 60.0;
pub const SIGHT: f32 = 200.0;

/// Draws a figure as near or as far as it is from `cam`: whole within [`NEAR`], in a
/// few boxes out to [`SIGHT`], dithering out over the last stretch before it.
pub fn draw_seen(look: &Look, feet: DVec3, facing: f32, pose: &Pose, cam: DVec3, out: &mut Vec<ParticleInstance>) {
    let d = feet.distance(cam);
    if d >= worldgen::scale::m64(SIGHT as f64) {
        return;
    }
    let from = out.len();
    if d < worldgen::scale::m64(NEAR as f64) {
        draw(look, feet, facing, pose, None, cam, out);
    } else {
        draw_far(look, feet, facing, pose, cam, out);
    }
    crate::particles::dither_since(out, from, crate::particles::dither_edge(d, worldgen::scale::m64(SIGHT as f64), worldgen::scale::m64(20.0)));
}

// Brass, and the glass of a lantern by day, when it is not lit.
const BRASS: Rgb = [150, 112, 58];
const GLASS: Rgb = [214, 200, 160];

/// Draws a lantern hung from the right hand of a figure drawn by `draw` with the same
/// `feet`, `facing` and `pose`, burning `lit` brightly (0 shuttered). Where its flame is,
/// in the world, for the light it throws.
// The player's figure is drawn at their own build now (#204), with `draw_lantern_by`;
// this stays for a figure of the wanderer's.
#[allow(dead_code)]
pub fn draw_lantern(feet: DVec3, facing: f32, pose: &Pose, lit: f32, cam: DVec3, out: &mut Vec<ParticleInstance>) -> DVec3 {
    draw_lantern_by(&Build::PLAYER, feet, facing, pose, lit, cam, out)
}

/// As [`draw_lantern`], in the hand of a figure of `build`: the player as they have
/// made themselves (#204), taller or shorter, broader or slighter.
pub fn draw_lantern_by(build: &Build, feet: DVec3, facing: f32, pose: &Pose, lit: f32, cam: DVec3, out: &mut Vec<ParticleInstance>) -> DVec3 {
    let yaw = facing - std::f32::consts::FRAC_PI_2;
    let (sy, cy) = yaw.sin_cos();
    // The hand, as `draw` puts it: down the arm from the shoulder, and on down the
    // forearm from the elbow, with the body leaning from the hips.
    let hips = Vec3::new(0.0, 9.0, 0.0);
    let (sl, cl) = (pose.lean + build.stoop).sin_cos();
    let arm = measures(build).1;
    let shoulder = Vec3::new(-(2.0 * build.girth + 0.5 * arm), 13.5, 0.0) - hips;
    let shoulder = hips + Vec3::new(shoulder.x, shoulder.y * cl - shoulder.z * sl, shoulder.y * sl + shoulder.z * cl);
    let along = |joint: Vec3, pitch: f32, down: f32| joint + Vec3::new(0.0, -down * pitch.cos(), -down * pitch.sin());
    let elbow = along(shoulder, pose.arm[0], 2.5);
    // Held a little out from the side, so it swings clear of the leg.
    let hand = along(elbow, pose.arm[0] + pose.fore[0], 3.0) + Vec3::new(-0.7, 0.0, 0.0);
    let base = (feet - cam).as_vec3() + Vec3::Y * pose.lift * build.scale;
    let cell = CELL * build.scale;
    let world = |p: Vec3| base + Vec3::new(p.x * cy - p.z * sy, p.y, p.x * sy + p.z * cy) * cell;
    // It hangs from its handle straight down, whatever the arm is doing.
    let pieces: [([f32; 3], [f32; 3], Rgb, f32); 5] = [
        ([0.0, -0.4, 0.0], [0.25, 0.8, 0.25], BRASS, 0.0),
        ([0.0, -1.0, 0.0], [1.5, 0.35, 1.5], BRASS, 0.0),
        ([0.0, -2.0, 0.0], [1.1, 1.7, 1.1], if lit > 0.0 { [255, 196, 110] } else { GLASS }, 4.0 * lit),
        ([0.0, -2.0, 0.0], [1.3, 1.6, 0.18], BRASS, 0.0),
        ([0.0, -3.0, 0.0], [1.6, 0.35, 1.6], BRASS, 0.0),
    ];
    for (at, size, color, glow) in pieces {
        out.push(ParticleInstance {
            pos: world(hand + Vec3::from(at)).into(),
            yaw,
            size: (Vec3::from(size) * CELL).into(),
            glow,
            color: linear(color),
            tilt: [0.0; 2],
            dissolve: 0.0,
        });
    }
    cam + world(hand + Vec3::new(0.0, -2.0, 0.0)).as_dvec3()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(pose: &Pose, facing: f32) -> Vec<ParticleInstance> {
        let mut out = Vec::new();
        draw(&WANDERER, DVec3::ZERO, facing, pose, None, DVec3::ZERO, &mut out);
        out
    }

    #[test]
    fn a_figure_standing_is_as_tall_as_the_player_and_stands_on_its_feet() {
        let out = boxes(&Pose::default(), 0.3);
        let low = out.iter().map(|b| b.pos[1] - b.size[1] * 0.5).fold(f32::MAX, f32::min);
        let high = out.iter().map(|b| b.pos[1] + b.size[1] * 0.5).fold(f32::MIN, f32::max);
        assert!(low.abs() < 1e-4, "feet at {low}");
        assert!((high - crate::player::HEIGHT as f32).abs() < 1e-3, "crown at {high}");
        // Narrow enough to pass wherever the player's body does, pack aside.
        assert!(out.iter().all(|b| b.pos[0].hypot(b.pos[2]) < m(0.45)));
    }

    #[test]
    fn the_furled_glider_rides_on_the_back_clear_of_the_pack_and_the_arms() {
        let mut out = Vec::new();
        draw(&WANDERER, DVec3::ZERO, std::f32::consts::FRAC_PI_2, &Pose::default(), Some(0.0), DVec3::ZERO, &mut out);
        // Facing along z, the figure's own frame is the world's: x aside, z ahead.
        let furl = linear(FURL);
        let rod: Vec<_> = out.iter().filter(|b| b.color == furl).collect();
        assert_eq!(rod.len(), 1);
        let (lo, hi) = (|k: usize| rod[0].pos[k] - rod[0].size[k] * 0.5, |k: usize| rod[0].pos[k] + rod[0].size[k] * 0.5);
        assert!(hi(2) < -CELL, "behind the back: {}", hi(2) / CELL);
        assert!(hi(0).abs().max(lo(0).abs()) <= 2.0 * CELL + 1e-4, "inside the arms");
        assert!(rod[0].size[1] > 6.0 * CELL, "upright");
        // No box of the pack reaches into it.
        let leather = [linear(LEATHER), linear(shade(LEATHER, 1.18)), linear(ROLL)];
        for b in out.iter().filter(|b| leather.contains(&b.color) && b.pos[2] < -CELL) {
            let apart = (0..3).any(|k| (b.pos[k] - rod[0].pos[k]).abs() >= (b.size[k] + rod[0].size[k]) * 0.5 + 1e-4);
            assert!(apart, "pack box at {:?} meets the rod", b.pos);
        }
    }

    #[test]
    fn it_faces_the_way_a_camera_at_that_yaw_looks() {
        for facing in [0.0, 1.0, 2.5, -1.2] {
            let out = boxes(&Pose::default(), facing);
            // The toes are ahead of the heels.
            let toes: Vec<_> = out.iter().filter(|b| (b.size[1] - CELL).abs() < 1e-4 && (b.size[2] - CELL).abs() < 1e-4 && b.pos[1] < CELL).collect();
            assert_eq!(toes.len(), 2);
            let ahead = Vec3::new(facing.cos(), 0.0, facing.sin());
            for t in toes {
                assert!(Vec3::from(t.pos).dot(ahead) > CELL, "{facing}: toe at {:?}", t.pos);
            }
        }
    }

    #[test]
    fn a_stride_swings_the_legs_apart_and_the_arms_against_them() {
        let g = Gait::striding(0.0, 4.0);
        let p = g.pose();
        assert!(p.leg[0] * p.leg[1] < 0.0 && p.arm[0] * p.arm[1] < 0.0);
        assert!(p.leg[0] * p.arm[0] < 0.0, "an arm swings with the other leg");
        assert!(p.shin.iter().all(|&k| k >= 0.0), "knees bend one way only");
        // Standing still, it comes to rest upright.
        let mut g = g;
        for _ in 0..200 {
            g.update(Doing::Afoot(0.0), 0.0, None, false, None, 0.0, 1.0 / 60.0);
        }
        assert!(g.pose().leg.iter().all(|l| l.abs() < 1e-3));
    }

    #[test]
    fn a_foot_comes_down_as_each_step_is_counted_and_the_legs_change_over_between() {
        let pose_at = |stride: f32| {
            let mut g = Gait::new(0.0);
            g.update(Doing::Afoot(4.0), stride, None, false, None, 0.0, 0.0);
            g.pose()
        };
        // At each count the legs are at full reach, the other leg leading from the last.
        let (first, second) = (pose_at(1.0), pose_at(2.0));
        assert!(first.leg[0] * second.leg[0] < 0.0 && (first.leg[0] + second.leg[0]).abs() < 1e-4);
        let reach = first.leg[0].abs();
        for k in 1..10 {
            assert!(pose_at(1.0 + k as f32 / 10.0).leg[0].abs() < reach + 1e-4);
        }
        // Half way between, one leg is passing the other.
        assert!(pose_at(1.5).leg[0].abs() < 1e-4);
        // Running reaches further and leans more than jogging.
        let pose_of = |speed: f32| Gait::striding(0.0, speed).pose();
        assert!(pose_of(6.9).leg[0].abs() > pose_of(4.0).leg[0].abs() && pose_of(6.9).lean > pose_of(4.0).lean);
    }

    #[test]
    fn the_hands_of_a_figure_gliding_are_at_the_grip() {
        let g = Gait::gliding(0.0);
        let out = boxes(&g.pose(), 0.0);
        let (ahead, up) = grip();
        // The hands: the two boxes of skin a cell tall and wide, two deep (a hair less across
        // and deep than the upper arm, #214).
        let skin = linear(WANDERER.skin);
        let near = |v: f32, cells: f32| (v - cells * CELL).abs() < 2.0 * INSET * CELL + 1e-4;
        let hands: Vec<_> = out.iter().filter(|b| b.color == skin && near(b.size[0], 1.0) && near(b.size[2], 2.0) && (b.size[1] - CELL).abs() < 1e-4).collect();
        assert_eq!(hands.len(), 2);
        for h in hands {
            assert!((h.pos[0] - ahead).abs() < 0.02 && (h.pos[1] - up).abs() < 0.02, "hand at {:?}, grip {ahead} {up}", h.pos);
            assert!((h.pos[2].abs() - 2.5 * CELL).abs() < 1e-3);
        }
    }

    #[test]
    fn what_is_carried_is_shaken_by_a_landing_and_comes_to_rest() {
        let mut g = Gait::new(0.0);
        let dt = 1.0 / 60.0;
        // Falling at five metres a second, then stopped by the ground.
        g.update(Doing::Falling, 0.0, None, false, None, -5.0, dt);
        g.update(Doing::Falling, 0.0, None, false, None, -5.0, dt);
        let mut thrown = [0.0f32; 2];
        for _ in 0..30 {
            g.update(Doing::Afoot(0.0), 0.0, None, false, None, 0.0, dt);
            let j = g.pose().jiggle;
            thrown = [thrown[0].max(j[0].abs()), thrown[1].max(j[1].abs())];
        }
        assert!(thrown[0] > m(0.01) && thrown[0] <= m(THROW) + 1e-5, "the pack moved {}", thrown[0]);
        assert!(thrown[1] > 0.05 && thrown[1] <= 0.26, "the rod swung {}", thrown[1]);
        for _ in 0..240 {
            g.update(Doing::Afoot(0.0), 0.0, None, false, None, 0.0, dt);
        }
        let j = g.pose().jiggle;
        assert!(j[0].abs() < m(0.002) && j[1].abs() < 0.01, "still moving: {j:?}");
        // However long the frame, it stays within its throw.
        g.update(Doing::Falling, 0.0, None, false, None, -40.0, 0.1);
        assert!(g.pose().jiggle[0].abs() <= m(THROW) + 1e-5);
    }

    #[test]
    fn the_arm_by_the_furled_glider_reaches_for_it_and_carries_it_up() {
        let g = Gait::new(0.0);
        let start = g.stowing(Doing::Afoot(0.0), 0.0);
        // Up past the shoulder and bent back behind the head; the other arm at rest.
        assert!(start.arm[1] < -std::f32::consts::PI && start.fore[1] < -1.0 && start.arm[0].abs() < 0.2);
        assert!(start.head > 0.3, "looks round at it");
        let end = g.stowing(Doing::Gliding, 1.0);
        assert!((end.arm[1] - REACH).abs() < 1e-4 && (end.arm[0] - REACH).abs() < 1e-4 && end.fore == [0.0; 2]);
    }

    /// Every box the player's figure is drawn with in a few poses, summed with weights
    /// by place in the list, so that any change to it shows.
    fn player_sum() -> (usize, f64) {
        let poses = [
            (Gait::new(0.3).pose(), Some(0.0)),
            (Gait::striding(1.1, 4.16).pose(), Some(0.0)),
            (Gait::striding(-2.0, 6.9).pose(), None),
            (Gait::gliding(0.7).pose(), None),
            (Gait::reaching(2.2, 0.6).pose(), Some(0.6)),
        ];
        let (mut n, mut sum) = (0, 0.0f64);
        for (k, (pose, furled)) in poses.iter().enumerate() {
            let mut out = Vec::new();
            let facing = 0.4 + k as f32;
            draw(&WANDERER, DVec3::new(10.5, 3.25, -7.0), facing, pose, *furled, DVec3::new(12.0, 5.0, -3.0), &mut out);
            n += out.len();
            for (i, b) in out.iter().enumerate() {
                let fields = [b.pos[0], b.pos[1], b.pos[2], b.yaw, b.size[0], b.size[1], b.size[2], b.glow, b.color[0], b.color[1], b.color[2], b.color[3], b.tilt[0], b.tilt[1], b.dissolve];
                for (j, v) in fields.iter().enumerate() {
                    sum += *v as f64 * ((i * 17 + j + 1) as f64).sqrt();
                }
            }
        }
        (n, sum)
    }

    /// The corners of each face of box `b` as drawn, with the way the face looks out: the
    /// box turned by its roll, then its pitch, then its yaw, as [`Frame::part`] has it.
    fn faces(b: &ParticleInstance) -> Vec<(Vec3, [Vec3; 4])> {
        let ((sr, cr), (sp, cp), (sy, cy)) = (b.tilt[1].sin_cos(), b.tilt[0].sin_cos(), b.yaw.sin_cos());
        let turn = |v: Vec3| {
            let v = Vec3::new(v.x * cr - v.y * sr, v.x * sr + v.y * cr, v.z);
            let v = Vec3::new(v.x, v.y * cp - v.z * sp, v.y * sp + v.z * cp);
            Vec3::new(v.x * cy - v.z * sy, v.y, v.x * sy + v.z * cy)
        };
        let axes = [turn(Vec3::X), turn(Vec3::Y), turn(Vec3::Z)];
        let (c, h) = (Vec3::from(b.pos), Vec3::from(b.size) * 0.5);
        let mut out = Vec::new();
        for k in 0..3 {
            let (u, v) = (axes[(k + 1) % 3] * h[(k + 1) % 3], axes[(k + 2) % 3] * h[(k + 2) % 3]);
            for s in [-1.0, 1.0] {
                let mid = c + axes[k] * h[k] * s;
                out.push((axes[k] * s, [mid - u - v, mid + u - v, mid + u + v, mid - u + v]));
            }
        }
        out
    }

    /// How much ground the faces `a` and `b`, both in one plane looking out along `n`,
    /// cover together: `a` clipped to `b`, its area.
    fn shared(n: Vec3, a: &[Vec3; 4], b: &[Vec3; 4]) -> f32 {
        let wind = |q: &[Vec3; 4]| (q[1] - q[0]).cross(q[2] - q[1]).dot(n);
        let mut b = *b;
        if wind(&b) < 0.0 {
            b.reverse();
        }
        let mut poly: Vec<Vec3> = a.to_vec();
        for i in 0..4 {
            let (p, q) = (b[i], b[(i + 1) % 4]);
            let side = |x: Vec3| (q - p).cross(x - p).dot(n);
            let mut next = Vec::new();
            for j in 0..poly.len() {
                let (s, e) = (poly[j], poly[(j + 1) % poly.len()]);
                let (ds, de) = (side(s), side(e));
                if ds >= 0.0 {
                    next.push(s);
                }
                if (ds >= 0.0) != (de >= 0.0) {
                    next.push(s + (e - s) * (ds / (ds - de)));
                }
            }
            poly = next;
            if poly.len() < 3 {
                return 0.0;
            }
        }
        (1..poly.len() - 1).map(|k| (poly[k] - poly[0]).cross(poly[k + 1] - poly[0]).dot(n).abs() * 0.5).sum()
    }

    /// Which of the boxes [`draw_doing`] puts out for `look` are the arms': on each side
    /// after the thigh (none under a skirt) and the shin, boot and toe (no shin under a
    /// robe), the upper arm, then the forearm and the hand.
    fn arm_boxes(look: &Look) -> Vec<usize> {
        let legs = usize::from(!look.garment.skirted()) + if look.garment == Garment::Robe { 2 } else { 3 };
        let side = legs + 3;
        (0..2).flat_map(|k| k * side + legs..(k + 1) * side).collect()
    }

    #[test]
    fn no_garment_shares_a_face_with_an_arm() {
        // Every garment and what is worn over it, on builds from slight to stout, in every
        // task, part of the way into each from standing, and walking: no face of an arm
        // lies in the plane of a face of anything else drawn, looking out the same way
        // over the same ground, which would flicker between the two as the view moves.
        let mut shared_faces = Vec::new();
        let builds = [Build::standing(1.7, 0.85, 1.0, 0.0), Build::standing(1.75, 1.0, 1.0, 0.0), Build::standing(1.8, 1.25, 1.0, 0.1), Build::standing(1.65, 1.4, 1.0, 0.2)];
        for build in builds {
            let mut poses: Vec<(String, Option<Task>, Pose)> = Vec::new();
            for task in Task::ALL {
                for clock in [0.0, 0.7, 1.9] {
                    let p = task_pose(task, &build, clock, 0.3);
                    poses.push((format!("{task:?} at {clock}"), Some(task), p));
                    if task != Task::Lie {
                        poses.push((format!("{task:?} half way at {clock}"), Some(task), planted(&Pose::default().toward(&p, 0.5))));
                    }
                }
            }
            for stride in 0..8 {
                let mut g = Gait::new(0.0);
                g.update(Doing::Afoot(1.4), stride as f32 * 0.25, None, false, None, 0.0, 0.0);
                poses.push((format!("walking {stride}"), None, g.pose()));
            }
            for garment in Garment::ALL {
                for layer in Layer::ALL {
                    for (rolled, carried) in [(false, Carried::None), (true, Carried::Basket), (false, Carried::Staff), (false, Carried::Axe)] {
                        let look = Look { build, garment, layer, rolled, carried, pack: false, scarf: false, ..WANDERER };
                        let arms = arm_boxes(&look);
                        for (what, task, pose) in &poses {
                            let pose = carrying(carried, *task, pose);
                            let mut out = Vec::new();
                            draw_posed(&look, DVec3::ZERO, 0.6, &pose, *task, DVec3::ZERO, &mut out);
                            let all: Vec<_> = out.iter().map(faces).collect();
                            for &i in &arms {
                                for (j, other) in all.iter().enumerate().filter(|&(j, _)| j != i) {
                                    for (n, a) in &all[i] {
                                        for (o, b) in other {
                                            if n.dot(*o) < 0.9999 || (a[0] - b[0]).dot(*n).abs() > 2e-3 {
                                                continue;
                                            }
                                            let area = shared(*n, a, b);
                                            if area > 1e-4 {
                                                shared_faces.push(format!("{garment:?} {layer:?} girth {} {carried:?} rolled {rolled}, {what}: arm box {i} and box {j} share {area:.4}", build.girth));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(shared_faces.is_empty(), "{} faces shared, e.g.\n{}", shared_faces.len(), shared_faces.iter().step_by(shared_faces.len() / 40 + 1).cloned().collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn the_players_arms_share_no_face_with_anything() {
        // The player as the wanderer and as rolled looks of every garment, with the pack
        // and the scarf, standing, walking, running, gliding and reaching for the glider:
        // no face of an arm in the plane of another's over the same ground (#214).
        let mut poses: Vec<(String, Pose, Option<f32>)> = vec![
            ("standing".into(), Gait::new(0.3).pose(), Some(0.0)),
            ("gliding".into(), Gait::gliding(0.7).pose(), None),
            ("reaching".into(), Gait::reaching(2.2, 0.6).pose(), Some(0.6)),
        ];
        for speed in [1.4, 4.16, 6.9] {
            for step in 0..8 {
                poses.push((format!("at {speed} m/s, step {step}"), Gait::striding_at(0.0, speed, step as f32 * 0.25).pose(), Some(0.0)));
            }
        }
        let mut shared_faces = Vec::new();
        for garment in Garment::ALL {
            let look = Look { garment, ..WANDERER };
            let arms = arm_boxes(&look);
            for (what, pose, furled) in &poses {
                let mut out = Vec::new();
                draw(&look, DVec3::ZERO, 0.6, pose, *furled, DVec3::ZERO, &mut out);
                let all: Vec<_> = out.iter().map(faces).collect();
                for &i in &arms {
                    for (j, other) in all.iter().enumerate().filter(|&(j, _)| j != i) {
                        for (n, a) in &all[i] {
                            for (o, b) in other {
                                if n.dot(*o) < 0.9999 || (a[0] - b[0]).dot(*n).abs() > 2e-3 {
                                    continue;
                                }
                                let area = shared(*n, a, b);
                                if area > 1e-4 {
                                    shared_faces.push(format!("{garment:?}, {what}: arm box {i} and box {j} share {area:.4}"));
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(shared_faces.is_empty(), "{} faces shared, e.g.\n{}", shared_faces.len(), shared_faces.iter().step_by(shared_faces.len() / 40 + 1).cloned().collect::<Vec<_>>().join("\n"));
    }

    /// Whether `p` is inside box `b`, less `give` all round.
    fn within(b: &ParticleInstance, p: Vec3, give: f32) -> bool {
        let f = faces(b);
        let c = Vec3::from(b.pos);
        (0..3).all(|k| (p - c).dot(f[2 * k + 1].0) <= b.size[k] * 0.5 - give)
    }

    /// Points over the faces of box `b`: its corners, the middles of its edges and faces.
    fn over(b: &ParticleInstance) -> Vec<Vec3> {
        let f = faces(b);
        let (c, h) = (Vec3::from(b.pos), Vec3::from(b.size) * 0.5);
        let ks = [-1.0, -0.5, 0.0, 0.5, 1.0];
        let mut out = Vec::new();
        for x in ks {
            for y in ks {
                for z in ks {
                    if [x, y, z].iter().any(|v: &f32| v.abs() == 1.0) {
                        out.push(c + f[1].0 * h.x * x + f[3].0 * h.y * y + f[5].0 * h.z * z);
                    }
                }
            }
        }
        out
    }

    #[test]
    fn a_hem_swings_with_the_stride_and_the_wind_and_no_leg_comes_out_of_its_side() {
        // Dresses and robes on a slight, a middling and a stout build, walking through a
        // stride, turning and in winds from every side up to a gale: the hem moves, and no
        // point of a leg that is as high and as deep as a band of the skirt is beside it
        // instead, which is a leg come out through the cloth.
        let builds = [Build::standing(1.6, 0.85, 1.0, 0.0), Build::standing(1.75, 1.0, 1.0, 0.0), Build::standing(1.7, 1.4, 1.0, 0.1)];
        let (top, bottom): (Rgb, Rgb) = ([0x11, 0x77, 0xcc], [0xcc, 0x44, 0x11]);
        let mut out_through = Vec::new();
        for garment in [Garment::Dress, Garment::Robe] {
            for build in builds {
                let look = Look { garment, top, bottom, build, pack: false, scarf: false, footwear: Footwear::Boots, ..WANDERER };
                let lower = linear(shade(bottom, 0.96));
                let skirt = [linear(bottom), lower];
                let legs = [linear(shins(&look)), linear(look.boots)];
                let mut hems = Vec::new();
                for step in 0..8 {
                    for wind in [Vec2::ZERO, Vec2::new(8.0, 0.0), Vec2::new(-8.0, 0.0), Vec2::new(0.0, 8.0), Vec2::new(0.0, -8.0), Vec2::new(3.0, 2.0)] {
                        for lag in [-0.3, 0.0, 0.3] {
                            let mut pose = Gait::striding_at(0.0, 1.3, step as f32 * 0.25).pose();
                            pose.cloth[2] = lag;
                            let mut out = Vec::new();
                            let air = Air { wind, clock: step as f32 * 0.4 };
                            draw_in(&look, DVec3::ZERO, 0.0, &pose, None, None, true, air, DVec3::ZERO, &mut out);
                            let bands: Vec<_> = out.iter().filter(|b| skirt.contains(&b.color)).collect();
                            if wind == Vec2::ZERO && lag == 0.0 {
                                hems.push(out.iter().filter(|b| b.color == lower).map(|b| b.tilt[1]).last().unwrap());
                            }
                            for leg in out.iter().filter(|b| legs.contains(&b.color)) {
                                for p in over(leg) {
                                    // Below the hem or before or behind the skirt, it shows as
                                    // it is meant to; within its height and depth, it must be
                                    // within it.
                                    let beside = bands.iter().any(|b| {
                                        let f = faces(b);
                                        let l = p - Vec3::from(b.pos);
                                        l.dot(f[3].0).abs() < b.size[1] * 0.5 - 0.02 && l.dot(f[5].0).abs() < b.size[2] * 0.5 - 0.02
                                    });
                                    if beside && !bands.iter().any(|b| within(b, p, -0.02)) {
                                        out_through.push(format!("{garment:?} girth {} step {step} wind {wind} lag {lag}: a leg at {p}", build.girth));
                                    }
                                }
                            }
                        }
                    }
                }
                // Walking, the hem swings from side to side.
                let reach = hems.iter().cloned().fold(f32::MIN, f32::max) - hems.iter().cloned().fold(f32::MAX, f32::min);
                assert!(reach > 0.2, "{garment:?} girth {}: the hem swings through only {reach} radians", build.girth);
            }
        }
        assert!(out_through.is_empty(), "{} points of legs out through the skirt, e.g.\n{}", out_through.len(), out_through.iter().step_by(out_through.len() / 30 + 1).cloned().collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn a_cloak_streams_downwind_and_a_hem_lags_a_turn() {
        let look = Look { layer: Layer::Cloak, garment: Garment::Dress, pack: false, ..WANDERER };
        let lower = linear(shade(shade(look.over, 0.95), 0.97));
        let foot = |wind: Vec2, pose: &Pose| {
            let mut out = Vec::new();
            draw_in(&look, DVec3::ZERO, 0.0, pose, None, None, false, Air { wind, clock: 0.0 }, DVec3::ZERO, &mut out);
            Vec3::from(out.iter().find(|b| b.color == lower).expect("the cloak's foot").pos)
        };
        let still = Pose { cloth: [0.0, 0.0, 0.0], ..Default::default() };
        let calm = foot(Vec2::new(0.01, 0.0), &still);
        // Facing along x, a wind toward -z blows across it, toward +x from ahead.
        for (wind, moved) in [(Vec2::new(0.0, -6.0), Vec3::Z * -1.0), (Vec2::new(0.0, 6.0), Vec3::Z), (Vec2::new(-6.0, 0.0), Vec3::X * -1.0)] {
            let d = foot(wind, &still) - calm;
            assert!(d.dot(moved) > 0.05 * CELL, "a wind {wind} moves the cloak's foot {d}");
        }
        // A wind from behind never brings it in against the legs.
        assert!(foot(Vec2::new(6.0, 0.0), &still).x <= calm.x + 1e-4);
        // The body turned: the hem lags behind, swings past and settles.
        let mut g = Gait::new(0.0);
        let mut lags = Vec::new();
        for k in 0..240 {
            g.update(Doing::Afoot(0.0), 0.0, Some(if k < 20 { 0.0 } else { 1.2 }), false, None, 0.0, 1.0 / 60.0);
            lags.push(g.pose().cloth[2]);
        }
        let most = lags.iter().cloned().fold(0.0f32, |a, b| if b.abs() > a.abs() { b } else { a });
        assert!(most < -0.1, "turning left, the hem lags right: {most}");
        assert!(lags.iter().any(|&l| l > 0.005), "it swings on past");
        assert!(lags.last().unwrap().abs() < 0.01, "and settles: {:?}", lags.last());
    }

    #[test]
    fn the_player_is_drawn_as_before() {
        // As drawn before anyone else could be (21215f0), but for the forearms drawn a hair
        // narrower than the upper arms, as the settlements' people's are (#214): the people
        // drawn on the same body must leave the player as they were, box for box.
        let (n, sum) = player_sum();
        assert_eq!(n, 162);
        assert!((sum - -748.0991800006).abs() < 1e-9, "player: {n} boxes, sum {sum:.12e}");
    }

    #[test]
    fn a_skirt_sat_on_the_ground_rests_on_it() {
        // Smocks, dresses and robes, on a child, a stout grown-up and a tall one, sat on
        // the ground through the pose: no box of the skirt goes into the ground. A smock's
        // skirt is its top's cloth, a dress's or a robe's the bottom's.
        let builds = [Build::standing(1.1, 0.9, 1.3, 0.0), Build::standing(1.62, 1.3, 1.0, 0.1), Build::standing(1.85, 1.0, 1.0, 0.0)];
        let (top, bottom): (Rgb, Rgb) = ([0x11, 0x77, 0xcc], [0xcc, 0x44, 0x11]);
        for garment in [Garment::Smock, Garment::Dress, Garment::Robe] {
            let skirt = if garment.skirted() { bottom } else { shade(top, 0.97) };
            let cloth = [linear(skirt), linear(shade(skirt, 0.96))];
            for build in builds {
                let look = Look { garment, top, bottom, build, pack: false, ..WANDERER };
                let mut seen = 0;
                for t in 0..8 {
                    let pose = task_pose(Task::SitLow, &build, t as f32 * 0.37, 0.2);
                    let mut out = Vec::new();
                    draw_at(&look, DVec3::ZERO, 0.3, &pose, Task::SitLow, DVec3::new(4.0, 2.0, 1.0), &mut out);
                    for b in &out {
                        // How far it reaches below its middle, pitched about its own x.
                        let (s, c) = b.tilt[0].sin_cos();
                        // Drawn about the camera, which stands 2 m over the feet.
                        let low = b.pos[1] + 2.0 - 0.5 * (b.size[1] * c.abs() + b.size[2] * s.abs());
                        if cloth.contains(&b.color) {
                            seen += 1;
                            assert!(low > -1e-3, "{garment:?} on {build:?} at {t}: the skirt reaches {low} m into the ground");
                        }
                    }
                }
                // A tier at each moment at least; a smock's is short enough for one.
                assert!(seen >= 8, "{garment:?} on {build:?}: only {seen} boxes of the skirt drawn");
            }
        }
    }

    #[test]
    fn a_figure_turns_the_short_way_round_to_its_heading() {
        let mut g = Gait::new(3.0);
        for _ in 0..120 {
            g.update(Doing::Afoot(2.0), 0.0, Some(-3.0), false, None, 0.0, 1.0 / 60.0);
        }
        let pi = std::f32::consts::PI;
        let off = (g.facing + 3.0 + pi).rem_euclid(2.0 * pi) - pi;
        assert!(off.abs() < 0.01, "{}", g.facing);
        assert!(g.facing > 3.0, "went the long way: {}", g.facing);
    }
}
