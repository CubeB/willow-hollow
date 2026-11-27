//! The light about the camera from what stays where it is (#210): the sky's, falling in
//! at doors and windows and under eaves, and the light of hearths, lanterns, embers and
//! any other fixed flame, each spread through the air a voxel at a time and stopped by
//! walls, so that a fire fills its own room and not the house next door.
//!
//! It is worked out on a thread of its own over a box of voxels round the camera (a
//! field, [`SIZE`]), from the same chunks the player walks on, and handed to the renderer
//! as a 3D texture that every pixel of near terrain reads once (`field_light` in
//! common.wgsl). Outside the box, and wherever the sky is open overhead, the light is as
//! it always was, so the outdoors by day is unchanged. Moving lights (a lantern in the
//! hand, a campfire's flicker, a villager's lamp) stay the renderer's few dynamic lamps.
//!
//! The field is worked out again only when the camera has gone some way from its middle,
//! a light has been lit, put out or turned up or down, or more of the world round about
//! has been generated: a few times a second at most while flying, every few seconds on
//! foot, and never while standing still.
//!
//! Anything that burns in one place can be lit with [`Lights::light`] and put out with
//! [`Lights::douse`]; hearths and the lanterns and embers built into the world are found
//! by themselves.

use std::{
    collections::{BinaryHeap, HashMap},
    hash::{Hash, Hasher},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};

use glam::{DVec3, IVec3};
use voxel::{CHUNK, Kind, PaddedChunk};
use worldgen::{World, world::GameWorld};

use crate::player::{Column, WorldVoxels};

/// How many voxels the field spans each way: x, y and z. 51 m across and 26 m high.
pub const SIZE: [i32; 3] = [128, 64, 128];
/// How far the camera may stray from the field's middle, each way, before it is worked
/// out again about where the camera is now. The light of anything within this much less
/// than half the field of the camera is never lost off its edge.
const SLACK: [i32; 3] = [16, 8, 16];
/// The light that is full, in the integer steps the spreading works in: the sky straight
/// overhead, or the very voxel a fire burns in.
const FULL: u16 = 1000;
/// How much the sky's light loses for each voxel it goes in out of the open, straight
/// and slantwise: from the doorway it is gone some 20 voxels (8 m) into the dark.
const SKY_STEP: (u16, u16) = (50, 71);
/// How much a fire's light loses for each voxel it goes, as it carries 40 voxels (16 m),
/// as a lantern's did.
const FIRE_STEP: (u16, u16) = (25, 35);
/// How bright the brightest fire is, a hearth built up for supper, against 1 for a
/// lantern. Anything brighter is as bright as this.
pub const BRIGHTEST: f32 = 1.5;
/// How often the homes about are looked at again for whose fire is lit, in seconds.
const HEARTHS_EVERY: f32 = 2.0;

/// A light that burns in one place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    /// Where it burns, in world voxels.
    pub at: DVec3,
    /// How brightly: 1 for a lantern, up to [`BRIGHTEST`]; 0 is out.
    pub bright: f32,
}

/// A field of light as worked out: `SIZE` voxels from `origin` (world voxels), x fastest
/// then y then z, four bytes to a voxel. In an open voxel: the sky's light, the fires'
/// light (each 0 to 255), 255, 0. In a solid one all four are 0, so that the renderer's
/// filtering, divided by the third byte, averages only the open voxels round a face.
pub struct Field {
    /// Different for every field worked out, so the renderer knows when to upload one.
    pub id: u64,
    pub origin: IVec3,
    pub texels: Vec<[u8; 4]>,
}

impl Field {
    /// The light at a world voxel, if it is in the field: how much of the sky's (0 to 1)
    /// and of the fires' (0 to 1, in the field's own measure), or None if it is solid.
    pub fn at(&self, p: IVec3) -> Option<(f32, f32)> {
        let q = p - self.origin;
        if q.cmplt(IVec3::ZERO).any() || q.cmpge(IVec3::from(SIZE)).any() {
            return None;
        }
        let t = self.texels[index(q)];
        (t[2] > 0).then(|| (t[0] as f32 / 255.0, t[1] as f32 / 255.0))
    }
}

fn index(q: IVec3) -> usize {
    ((q.z * SIZE[1] + q.y) * SIZE[0] + q.x) as usize
}

/// What one field is worked out from.
struct Job {
    id: u64,
    origin: IVec3,
    /// The columns the box reaches into, those that are held.
    columns: HashMap<(i32, i32), Column>,
    sources: Vec<(IVec3, f32)>,
}

/// What the field last asked for was worked out from, to tell when to ask again.
#[derive(Clone, Copy, PartialEq)]
struct Basis {
    origin: IVec3,
    sources: u64,
    columns: usize,
}

/// The fixed lights about the camera, and the field of light they and the sky make.
pub struct Lights {
    /// Lights lit through [`Lights::light`], by the key they were lit with.
    kept: HashMap<u64, Source>,
    /// The fires of the homes about, with the top of each one's chimney, as last looked for.
    hearths: Vec<(DVec3, DVec3)>,
    hearths_timer: f32,
    field: Option<Arc<Field>>,
    /// What the field being worked out, or the last one, was asked for with.
    asked: Option<Basis>,
    busy: bool,
    worker: Option<(Sender<Job>, Receiver<Field>)>,
    next_id: u64,
}

impl Lights {
    pub fn new() -> Self {
        Self { kept: HashMap::new(), hearths: Vec::new(), hearths_timer: 0.0, field: None, asked: None, busy: false, worker: None, next_id: 1 }
    }

    /// Lights a fixed light, or moves it or changes how bright it is: a lamp lit, a torch
    /// set in a wall. `key` is the caller's own, to put it out again by: the lamps the
    /// player lights (#211, `lamps.rs`) are lit with this.
    pub fn light(&mut self, key: u64, at: DVec3, bright: f32) {
        self.kept.insert(key, Source { at, bright });
    }

    /// Puts out the light lit with `key`, if there is one.
    #[allow(dead_code)]
    pub fn douse(&mut self, key: u64) {
        self.kept.remove(&key);
    }

    /// The fires of the lived-in homes about the camera, as last looked for: where each
    /// burns and the top of its chimney. Their flames are drawn from here (#211).
    pub fn hearths(&self) -> &[(DVec3, DVec3)] {
        &self.hearths
    }

    /// The field last worked out, for the renderer.
    pub fn field(&self) -> Option<&Field> {
        self.field.as_deref()
    }

    /// The fires of the lived-in homes about `camera`, looked for again every couple of
    /// seconds, each as bright as its household keeps it at `hour` (as its chimney
    /// smokes: built up for breakfast and supper, banked for the night).
    fn hearth_lights(&mut self, dt: f32, world: &GameWorld, camera: DVec3, hour: f32) -> impl Iterator<Item = Source> + '_ {
        self.hearths_timer -= dt;
        if self.hearths_timer <= 0.0 {
            self.hearths_timer = HEARTHS_EVERY;
            let reach = SIZE[0];
            self.hearths = world.hearths_near(camera.x.floor() as i32, camera.z.floor() as i32, reach);
        }
        self.hearths.iter().map(move |&(at, top)| Source { at, bright: 0.45 + 1.05 * crate::chimneys::smokes(top, hour) })
    }

    /// Asks for the field to be worked out again if it needs to be, and takes in one that
    /// has been. `lamps` are the lit voxels of the world about (lanterns and embers, see
    /// `Streamer::lamps_near`). Call once a frame; it never waits. Columns not generated
    /// yet are asked for in the background and taken as open air until they come.
    pub fn update(&mut self, dt: f32, world: &GameWorld, camera: DVec3, hour: f32, voxels: &mut WorldVoxels, lamps: impl Iterator<Item = IVec3>) {
        if let Some((_, done)) = &self.worker {
            while let Ok(field) = done.try_recv() {
                self.field = Some(Arc::new(field));
                self.busy = false;
            }
        }
        if self.busy {
            return;
        }
        let Some(job) = self.job(dt, world, camera, hour, lamps, |col| voxels.column_lazily(col)) else { return };
        let (ask, _) = self.worker.get_or_insert_with(|| {
            let (ask, jobs) = channel::<Job>();
            let (reply, done) = channel();
            let solid = solid_table(world.materials());
            std::thread::Builder::new()
                .name("light".into())
                .spawn(move || {
                    crate::threads::background();
                    // Ends when the game drops `ask`.
                    while let Ok(job) = jobs.recv() {
                        if reply.send(build(&job, &solid)).is_err() {
                            break;
                        }
                    }
                })
                .expect("light thread");
            (ask, done)
        });
        self.busy = ask.send(job).is_ok();
    }

    /// Works the field out there and then, generating the columns it needs: for a
    /// screenshot, which is drawn once.
    pub fn settle(&mut self, world: &GameWorld, camera: DVec3, hour: f32, voxels: &mut WorldVoxels, lamps: impl Iterator<Item = IVec3>) {
        if let Some(job) = self.job(0.0, world, camera, hour, lamps, |col| Some(voxels.column(col))) {
            let lights = job.sources.len();
            let start = std::time::Instant::now();
            let field = build(&job, &solid_table(world.materials()));
            let ms = start.elapsed().as_secs_f32() * 1000.0;
            let here = field.at(camera.floor().as_ivec3());
            log::info!("light: {lights} fixed lights in the field, {} hearths about, worked out in {ms:.0} ms; at the camera {here:?} (sky, fire)", self.hearths.len());
            // Where the fires are, to aim a shot into a room (RUST_LOG=game=debug).
            for (at, _) in &self.hearths {
                log::debug!("hearth at {:.0},{:.0},{:.0}", at.x, at.y, at.z);
            }
            for (at, bright) in &job.sources {
                log::debug!("fixed light at {},{},{}, {bright}", at.x, at.y, at.z);
            }
            self.field = Some(Arc::new(field));
        }
    }

    /// What to work the field out from, if it needs working out again.
    fn job(&mut self, dt: f32, world: &GameWorld, camera: DVec3, hour: f32, lamps: impl Iterator<Item = IVec3>, mut column: impl FnMut((i32, i32)) -> Option<Column>) -> Option<Job> {
        let here = camera.floor().as_ivec3();
        let half = IVec3::from(SIZE) / 2;
        let slack = IVec3::from(SLACK);
        let origin = match self.asked {
            Some(b) if (here - (b.origin + half)).abs().cmple(slack).all() => b.origin,
            // Whole chunks' worth of steps, so that the field is laid the same way whenever
            // it comes back to a place.
            _ => (here - half).div_euclid(IVec3::splat(8)) * 8,
        };
        let mut sources: Vec<(IVec3, f32)> = lamps.map(|p| (p, 1.0)).collect();
        sources.extend(self.kept.values().map(|s| (s.at.floor().as_ivec3(), s.bright)));
        let hearths: Vec<Source> = self.hearth_lights(dt, world, camera, hour).collect();
        sources.extend(hearths.iter().map(|s| (s.at.floor().as_ivec3(), s.bright)));
        let end = origin + IVec3::from(SIZE);
        sources.retain(|(p, b)| *b > 0.0 && p.cmpge(origin).all() && p.cmplt(end).all());
        // Brightness in sixteenths: a fire that changes less than that is not worth
        // working the whole field out again for.
        for s in &mut sources {
            s.1 = (s.1.min(BRIGHTEST) * 16.0).round() / 16.0;
        }
        sources.sort_by(|a, b| a.0.to_array().cmp(&b.0.to_array()).then(a.1.total_cmp(&b.1)));
        sources.dedup_by(|a, b| a.0 == b.0);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (p, b) in &sources {
            p.to_array().hash(&mut h);
            b.to_bits().hash(&mut h);
        }
        let mut columns = HashMap::new();
        for cz in origin.z.div_euclid(CHUNK)..=(end.z - 1).div_euclid(CHUNK) {
            for cx in origin.x.div_euclid(CHUNK)..=(end.x - 1).div_euclid(CHUNK) {
                if let Some(c) = column((cx, cz)) {
                    columns.insert((cx, cz), c);
                }
            }
        }
        let basis = Basis { origin, sources: h.finish(), columns: columns.len() };
        if self.asked == Some(basis) {
            return None;
        }
        self.asked = Some(basis);
        let id = self.next_id;
        self.next_id += 1;
        Some(Job { id, origin, columns, sources })
    }
}

/// What is at height `y` of a column's chunks, as `player::voxel_in` has it: rock below
/// the lowest chunk and air above the highest.
fn voxel_at(chunks: &[(i32, PaddedChunk)], x: i32, y: i32, z: i32) -> voxel::Voxel {
    let cy = y.div_euclid(CHUNK);
    match chunks.iter().find(|(c, _)| *c == cy) {
        Some((_, chunk)) => chunk.get(x.rem_euclid(CHUNK) as usize + 1, y.rem_euclid(CHUNK) as usize + 1, z.rem_euclid(CHUNK) as usize + 1),
        None if chunks.first().is_some_and(|(lowest, _)| cy < *lowest) => worldgen::materials::STONE,
        None => voxel::AIR,
    }
}

/// The 18 steps from a voxel to those that share a face or an edge with it: (dx, dy, dz)
/// and whether it is slantwise.
fn steps() -> Vec<(IVec3, bool)> {
    let mut out = Vec::new();
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let d = IVec3::new(dx, dy, dz);
                let n = d.abs().element_sum();
                if n == 1 || n == 2 {
                    out.push((d, n == 2));
                }
            }
        }
    }
    out
}

/// Spreads light from `seeds` through the open voxels, each step losing `cost` (straight,
/// slantwise), keeping the brightest that reaches each. A slantwise step is only taken
/// past an open voxel, so that light does not squeeze between two blocks meeting at an
/// edge. The seeds themselves may be solid: a lantern's own voxel lights round it.
fn spread(open: &[bool], level: &mut [u16], seeds: impl Iterator<Item = usize>, cost: (u16, u16)) {
    let size = IVec3::from(SIZE);
    let steps = steps();
    let mut heap: BinaryHeap<(u16, u32)> = seeds.map(|i| (level[i], i as u32)).collect();
    while let Some((v, i)) = heap.pop() {
        let i = i as usize;
        if v < level[i] {
            continue;
        }
        let x = i as i32 % size.x;
        let y = (i as i32 / size.x) % size.y;
        let z = i as i32 / (size.x * size.y);
        let p = IVec3::new(x, y, z);
        for &(d, slant) in &steps {
            let c = if slant { cost.1 } else { cost.0 };
            if v <= c {
                continue;
            }
            let q = p + d;
            if q.cmplt(IVec3::ZERO).any() || q.cmpge(size).any() {
                continue;
            }
            let j = index(q);
            if !open[j] || level[j] >= v - c {
                continue;
            }
            if slant {
                // One of the two voxels it passes by must be open.
                let (a, b) = match (d.x == 0, d.y == 0, d.z == 0) {
                    (true, _, _) => (IVec3::new(0, d.y, 0), IVec3::new(0, 0, d.z)),
                    (_, true, _) => (IVec3::new(d.x, 0, 0), IVec3::new(0, 0, d.z)),
                    _ => (IVec3::new(d.x, 0, 0), IVec3::new(0, d.y, 0)),
                };
                if !open[index(p + a)] && !open[index(p + b)] {
                    continue;
                }
            }
            level[j] = v - c;
            heap.push((v - c, j as u32));
        }
    }
}

/// What lets light by, by material id: [`OPEN`], [`SOLID`] or [`CAVE`]. Leaves and water
/// are open.
fn solid_table(mats: &voxel::Materials) -> Vec<u8> {
    (0..mats.len())
        .map(|i| match mats.get(i as voxel::Voxel).kind {
            Kind::Solid if crate::player::is_cave_rock(i as voxel::Voxel) => CAVE,
            Kind::Solid => SOLID,
            _ => OPEN,
        })
        .collect()
}
const OPEN: u8 = 0;
const SOLID: u8 = 1;
/// The darkened rock of a cave (`materials::cave_rock`). It stops light as any rock does,
/// but what lies under it is taken to be in the open: a cave's dark is in the colour of
/// its rock already, and the eye opens up to it (`player::enclosure`), as it did before
/// there was a field, so caves are lit as they were.
const CAVE: u8 = 2;

/// Works out the field for `job`, with `solid` saying which materials stop light.
fn build(job: &Job, solid: &[u8]) -> Field {
    let size = IVec3::from(SIZE);
    let n = (size.x * size.y * size.z) as usize;
    let mut open = vec![true; n];
    let mut sky = vec![0u16; n];
    let top = job.origin.y + size.y;
    for z in 0..size.z {
        for x in 0..size.x {
            let (wx, wz) = (job.origin.x + x, job.origin.z + z);
            // A column not generated yet is open air, as everything was before.
            let Some(chunks) = job.columns.get(&(wx.div_euclid(CHUNK), wz.div_euclid(CHUNK))) else {
                for y in 0..size.y {
                    sky[index(IVec3::new(x, y, z))] = FULL;
                }
                continue;
            };
            for y in 0..size.y {
                open[index(IVec3::new(x, y, z))] = solid[voxel_at(chunks, wx, job.origin.y + y, wz) as usize] == OPEN;
            }
            // Open to the sky down from the top of the field, if nothing stands over it.
            let ceiling = chunks.last().map_or(top, |(cy, _)| (cy + 1) * CHUNK);
            if (top..ceiling).any(|y| solid[voxel_at(chunks, wx, y, wz) as usize] == SOLID) {
                continue;
            }
            for y in (0..size.y).rev() {
                let i = index(IVec3::new(x, y, z));
                if !open[i] {
                    if solid[voxel_at(chunks, wx, job.origin.y + y, wz) as usize] == SOLID {
                        break;
                    }
                    continue;
                }
                sky[i] = FULL;
            }
        }
    }
    // Only the open sky beside the shade spreads into it: under eaves, in at doors and
    // windows, into the mouth of a cave.
    let edge = |i: usize, p: IVec3| -> bool {
        sky[i] == FULL
            && [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::NEG_Y].iter().any(|&d| {
                let q = p + d;
                q.cmpge(IVec3::ZERO).all() && q.cmplt(size).all() && open[index(q)] && sky[index(q)] < FULL
            })
    };
    let mut seeds = Vec::new();
    for z in 0..size.z {
        for y in 0..size.y {
            for x in 0..size.x {
                let p = IVec3::new(x, y, z);
                let i = index(p);
                if edge(i, p) {
                    seeds.push(i);
                }
            }
        }
    }
    spread(&open, &mut sky, seeds.into_iter(), SKY_STEP);
    let mut fire = vec![0u16; n];
    let mut lit = Vec::new();
    for &(p, bright) in &job.sources {
        let i = index(p - job.origin);
        // A fire's light is worked out as how far it goes; the shader makes it fall off
        // as the sixth power of what is left, so this starts a dimmer one nearer the end.
        let start = (FULL as f32 * (bright / BRIGHTEST).clamp(0.0, 1.0).powf(1.0 / 6.0)).round() as u16;
        if start > fire[i] {
            fire[i] = start;
            lit.push(i);
        }
    }
    spread(&open, &mut fire, lit.into_iter(), FIRE_STEP);
    let byte = |v: u16| ((v as u32 * 255 + FULL as u32 / 2) / FULL as u32) as u8;
    let texels = (0..n).map(|i| if open[i] { [byte(sky[i]), byte(fire[i]), 255, 0] } else { [0; 4] }).collect();
    Field { id: job.id, origin: job.origin, texels }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldgen::materials as mat;

    /// A column of air with a stone room in it: walls, floor and roof, a door in one
    /// wall, and a fire inside.
    fn room(sources: Vec<(IVec3, f32)>) -> Field {
        let mats = worldgen::materials::build();
        let mut chunk = PaddedChunk::new();
        // The room spans 4..=14 in x and z, its floor at y 0 and its roof at y 6.
        for x in 4..=14 {
            for z in 4..=14 {
                for y in 0..=6 {
                    let wall = x == 4 || x == 14 || z == 4 || z == 14 || y == 0 || y == 6;
                    let door = x == 4 && z == 9 && (1..=3).contains(&y);
                    if wall && !door {
                        chunk.set(x as usize + 1, y as usize + 1, z as usize + 1, mat::STONE);
                    }
                }
            }
        }
        let columns = HashMap::from([((0, 0), Arc::new(vec![(0, chunk)]))]);
        let job = Job { id: 1, origin: IVec3::new(-48, -16, -48), columns, sources };
        build(&job, &solid_table(&mats))
    }

    #[test]
    fn the_sky_comes_in_at_the_door_and_fades_into_the_room() {
        let field = room(Vec::new());
        let outside = field.at(IVec3::new(2, 1, 9)).unwrap().0;
        let doorway = field.at(IVec3::new(5, 1, 9)).unwrap().0;
        let back = field.at(IVec3::new(13, 1, 9)).unwrap().0;
        assert_eq!(outside, 1.0);
        assert!(doorway < 1.0 && doorway > 0.8, "{doorway}");
        assert!(back < doorway && back < 0.7, "{back}");
        assert!(field.at(IVec3::new(4, 4, 9)).is_none(), "the wall is solid");
    }

    #[test]
    fn a_fire_lights_its_room_and_not_beyond_the_wall() {
        let field = room(vec![(IVec3::new(12, 1, 9), BRIGHTEST)]);
        let near = field.at(IVec3::new(11, 1, 9)).unwrap().1;
        let far_side = field.at(IVec3::new(6, 1, 9)).unwrap().1;
        assert!(near > 0.9 && far_side > 0.0 && far_side < near, "{near} {far_side}");
        // Just outside the back wall the fire is a voxel away, but its light has to go
        // round by the door.
        let behind = field.at(IVec3::new(15, 1, 9)).unwrap().1;
        assert!(behind < far_side, "{behind} {far_side}");
    }
}
