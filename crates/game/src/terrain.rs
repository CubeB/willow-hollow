//! Chunk streaming: generates and meshes chunk columns around the camera on worker
//! threads and keeps their GPU buffers.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicI32, AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::Instant,
};

use glam::{DVec3, IVec3};
use voxel::{
    CHUNK, PAD,
    mesh::{CELLS, ChunkMesh, Falls, Vertex, add_plants, cover_columns, mesh_chunk_under_sky, tag_sward, tag_trees, wash_map},
};
use worldgen::{Cascade, SpringMark, Surf, World, features, scale::m, world::GameWorld};

use crate::{
    arena::{MeshSpan, VertexArena},
    gfx::Gpu,
    lod,
};

pub struct GpuChunk {
    /// Level of detail: this chunk's voxels are `2^level` times the size of real ones.
    pub level: u8,
    /// Chunk coordinates at this level (world voxel position / (32 * 2^level)).
    pub pos: IVec3,
    pub opaque: Option<MeshSpan>,
    pub water: Option<MeshSpan>,
    /// Where each face direction starts within `opaque`, in quads.
    pub faces: [u32; 13],
    /// The biomes (as u8) on a 5 x 5 grid over the column, corners and edges included
    /// (shared with the neighbours), x fastest, a byte each, for the snow lying there
    /// (see `season::Places` and `grid_snow` in ground.wgsl).
    pub biomes: [u32; 8],
    /// The skylines toward sunrise and toward sunset (`farview::Skylines`) at the four
    /// corners of the column, x fastest, so hills shade it beyond the shadow maps.
    pub skylines: [[u8; 2]; 4],
    /// The lie of the land (`farview::slope_at`) at the same four corners, to light it by
    /// once its voxels are too small to tell apart.
    pub slopes: [[i8; 2]; 4],
    /// How far the land lies in a hollow or on a ridge (`farview::hollow_at`) at the same
    /// four corners, for the sky to light it less or more by once it is far off.
    pub hollows: [u8; 4],
}

/// Levels of detail, the first being full-size voxels.
pub const LEVELS: usize = 3;

/// A column at some level of detail: (level, x, z), in columns of that level.
type Col = (u8, i32, i32);

/// How far out each level is loaded, in full-size columns from the camera. Each reaches
/// twice as far as the one finer than it, and all the way in underneath it: whenever the
/// finer one is not there yet (at first, or flying faster than it can be built), the
/// coarser one is drawn in its place, rather than nothing at all. Being coarse, the part
/// lying under the finer levels is an eighth of a level's columns.
fn reach(level: u8, radius: i32) -> f32 {
    radius as f32 * step(level)
}

/// How many full-size columns one column of a level spans.
fn step(level: u8) -> f32 {
    (1 << level) as f32
}

/// What a column's chunks carry of the land around them, for lighting and snow: see
/// the fields of the same names on [`GpuChunk`].
#[derive(Clone, Copy, Default)]
struct Marks {
    biomes: [u32; 8],
    skylines: [[u8; 2]; 4],
    slopes: [[i8; 2]; 4],
    hollows: [u8; 4],
    /// The skylines of a continent under a corner were still being worked out: the
    /// column is built again once they are, rather than with the wrong ones for good.
    unready: bool,
}

impl Marks {
    fn of(world: &GameWorld, col: Col) -> Self {
        CHUNK_WATCH.set(col, watch::MARKS);
        // A grid of points in world voxels, whose edges neighbouring columns share.
        let size = CHUNK << col.0;
        let (x, z) = (col.1 * size, col.2 * size);
        let mut biomes = [0u32; 8];
        for k in 0..25 {
            let (dx, dz) = ((k % 5) as i32 * size / 4, (k / 5) as i32 * size / 4);
            biomes[k / 4] |= (crate::farview::biome_at(world, x + dx, z + dz) as u32) << (8 * (k % 4));
        }
        let corners = [(0, 0), (size, 0), (0, size), (size, size)];
        let skylines = corners.map(|(dx, dz)| crate::farview::skylines_at(world, x + dx, z + dz));
        Self {
            biomes,
            skylines: skylines.map(|s| s.unwrap_or_default()),
            slopes: corners.map(|(dx, dz)| crate::farview::slope_at(world, x + dx, z + dz)),
            hollows: corners.map(|(dx, dz)| crate::farview::hollow_at(world, x + dx, z + dz)),
            unready: skylines.iter().any(Option::is_none),
        }
    }
}

/// Whether a column can be built now without waiting on anything: its continent made
/// and the skylines at its corners worked out. Whatever is not ready is started on.
/// Whether what is in column `col` can change with the years and seasons: whether a
/// settlement or its fields reach it (#207).
fn changes_with_years(world: &GameWorld, (level, x, z): Col) -> bool {
    let span = CHUNK * (1 << level);
    world.changes_with_years(x * span, z * span, span)
}

fn ready_to_build(world: &GameWorld, col: Col) -> bool {
    let size = CHUNK << col.0;
    let (x, z) = (col.1 * size, col.2 * size);
    let (mx, mz) = worldgen::macro_layout::cell_of(x, z);
    world.continent_soon(mx, mz).is_some()
        && [(0, 0), (size, 0), (0, size), (size, size)].iter().all(|(dx, dz)| crate::farview::skylines_at(world, x + dx, z + dz).is_some())
}

/// A column's meshes as they go to the GPU: all their vertices in one run, so that the
/// column takes one span of the arena and one write.
struct ColumnMesh {
    /// Each chunk's opaque vertices then its water, chunk after chunk from the bottom.
    verts: Vec<Vertex>,
    chunks: Vec<ChunkPart>,
}

/// One chunk of a [`ColumnMesh`]: its height in chunks, how many quads of opaque and
/// of water it has, and where each face direction starts within the opaque ones.
struct ChunkPart {
    cy: i32,
    opaque: u32,
    water: u32,
    faces: [u32; 13],
}

impl ColumnMesh {
    /// Packs the chunk meshes of a column, in order of height, into one.
    fn pack(meshes: Vec<(i32, ChunkMesh)>) -> Self {
        let total = meshes.iter().map(|(_, m)| m.opaque.len() + m.water.len()).sum();
        let mut verts = Vec::with_capacity(total);
        let mut chunks = Vec::with_capacity(meshes.len());
        for (cy, mesh) in meshes {
            verts.extend_from_slice(&mesh.opaque);
            verts.extend_from_slice(&mesh.water);
            let quads = |v: &[Vertex]| (v.len() / 4) as u32;
            chunks.push(ChunkPart { cy, opaque: quads(&mesh.opaque), water: quads(&mesh.water), faces: mesh.faces });
        }
        Self { verts, chunks }
    }
}

struct ColumnResult {
    col: Col,
    marks: Marks,
    /// None if the job was skipped because the camera had moved away.
    chunks: Option<ColumnMesh>,
    /// Whether the small plants are in these meshes.
    planted: bool,
    cascades: Vec<Cascade>,
    springs: Vec<SpringMark>,
    surf: Vec<Surf>,
    /// Lit lantern voxels in these chunks, in world voxels.
    lamps: Vec<IVec3>,
    /// What grows here that can be gathered (see [`Streamer::growing_near`]).
    growing: Vec<(IVec3, voxel::Voxel)>,
    gen_ms: f32,
    mesh_ms: f32,
    /// The world's epoch when the job began (see `GameWorld::epoch`): a column begun
    /// before the year turned may show the year before.
    epoch: u64,
}

impl ColumnResult {
    /// A result with only these set, and nothing found in the column. Every result is
    /// made from this, with whatever else its job found written over it, so that a
    /// field added later needs a value here and nowhere else.
    fn new(col: Col, marks: Marks, chunks: Option<Vec<(i32, ChunkMesh)>>, planted: bool) -> Self {
        Self {
            col,
            marks,
            // Packed here, on the worker, so the main thread only has to copy it once.
            chunks: chunks.map(ColumnMesh::pack),
            planted,
            cascades: Vec::new(),
            springs: Vec::new(),
            surf: Vec::new(),
            lamps: Vec::new(),
            growing: Vec::new(),
            gen_ms: 0.0,
            mesh_ms: 0.0,
            epoch: 0,
        }
    }

    /// A job skipped because the camera had moved away.
    fn skipped(col: Col) -> Self {
        Self::new(col, Marks::default(), None, false)
    }
}

#[derive(Default, Clone, Copy)]
pub struct Stats {
    pub columns: usize,
    pub chunks: usize,
    pub quads: u64,
    pub mesh_bytes: u64,
    pub arena_bytes: u64,
    pub queued: usize,
    pub in_flight: usize,
    /// Smoothed per-column times on a worker thread.
    pub gen_ms: f32,
    pub mesh_ms: f32,
    /// For each level: columns built, and the worker time generating and meshing them
    /// in total, in milliseconds.
    pub built: [(u32, f32, f32); LEVELS],
    /// This frame, for the per-frame log: ms in rebuild_wanted, ms in the upload loop,
    /// columns received, vertex bytes uploaded, and bytes the arena grew by (all of
    /// which the GPU copies over that frame).
    pub f_rebuild_ms: f32,
    pub f_upload_ms: f32,
    pub f_received: u32,
    pub f_bytes: u64,
    pub f_grown: u64,
}

/// How long uploading a column takes, as running averages of the time a column took
/// and of its size: a column is expected to take that time in proportion to its size.
struct UploadCost {
    ms: f32,
    bytes: f32,
}

impl Default for UploadCost {
    /// About what a column measured, until there are columns to go by.
    fn default() -> Self {
        Self { ms: 0.1, bytes: 128.0 * 1024.0 }
    }
}

impl UploadCost {
    fn predict(&self, bytes: f32) -> f32 {
        self.ms * bytes / self.bytes.max(1.0)
    }

    /// Takes in a column of `bytes` that took `ms`. A column held up far longer than
    /// the budget, by the thread being pre-empted say, counts as just over it, so that
    /// one such stall does not hold back the columns after it for long.
    fn learn(&mut self, bytes: f32, ms: f32, budget: f32) {
        if bytes > 0.0 && budget.is_finite() {
            self.ms += (ms.min(budget) - self.ms) * 0.05;
            self.bytes += (bytes - self.bytes) * 0.05;
        }
    }
}

/// Camera column and load radius, shared with workers so stale jobs can bail out.
struct Focus {
    cx: AtomicI32,
    cz: AtomicI32,
    radius: AtomicI32,
}

impl Focus {
    /// Distance from the camera's column to the middle of `col`, in full-size columns.
    fn distance(&self, col: Col) -> f32 {
        let s = step(col.0);
        let dx = (col.1 as f32 + 0.5) * s - (self.cx.load(Ordering::Relaxed) as f32 + 0.5);
        let dz = (col.2 as f32 + 0.5) * s - (self.cz.load(Ordering::Relaxed) as f32 + 0.5);
        dx.hypot(dz)
    }

    fn in_range(&self, col: Col, slack: i32) -> bool {
        let outer = reach(col.0, self.radius.load(Ordering::Relaxed));
        self.distance(col) <= outer + slack as f32 * step(col.0)
    }
}

pub struct Streamer {
    world: Arc<GameWorld>,
    /// Trees rebuilt for the coarser levels.
    models: Arc<lod::Models>,
    pool: rayon::ThreadPool,
    tx: Sender<ColumnResult>,
    rx: Receiver<ColumnResult>,
    columns: HashMap<Col, Vec<GpuChunk>>,
    /// Loaded columns that were built without their small plants, being too far away
    /// for them to be drawn.
    bare: HashSet<Col>,
    /// Loaded columns made before the year or season last turned or a boon was granted
    /// that a settlement or its fields reach (#207): wanted again, their old meshes
    /// shown until the new are ready. And the world's epoch they are judged by.
    stale: HashSet<Col>,
    epoch: u64,
    arena: VertexArena,
    /// Cascade lips in each loaded column, for spray and sound.
    cascades: HashMap<Col, Vec<Cascade>>,
    springs: HashMap<Col, Vec<SpringMark>>,
    surf: HashMap<Col, Vec<Surf>>,
    /// Lantern voxels in each loaded column, to light the ground around them.
    lamps: HashMap<Col, Vec<IVec3>>,
    /// The blooms, caps, berries and reed heads in each loaded column, each with the
    /// voxel it is in: what can be gathered, as the meshes really have it.
    growing: HashMap<Col, Vec<(IVec3, voxel::Voxel)>>,
    pending: HashSet<Col>,
    /// Columns still to request, the most pressing last (so it is popped first).
    wanted: Vec<Col>,
    /// Columns whose continent or skylines were not ready when they came to be built,
    /// sent back by the workers rather than kept waiting, and asked for again once ready.
    waiting: Vec<Col>,
    waits: (Sender<Col>, Receiver<Col>),
    /// When `waiting` was last looked through.
    retried: Instant,
    /// A finished column taken from the workers that would have run past the frame's
    /// upload budget: the first to go up next frame. Still counted as pending.
    held: Option<ColumnResult>,
    /// What uploading a column has been taking, to tell whether the next fits.
    upload_cost: UploadCost,
    /// When a column last arrived, or there was nothing to wait for: how a hang is told.
    progressed: Instant,
    /// Whether the hang has been reported, so it is reported once.
    hung: bool,
    /// How far out each level is drawn (see `bands`), following what is loaded.
    shown: [f32; LEVELS],
    last_update: Option<Instant>,
    center: Option<(i32, i32)>,
    focus: Arc<Focus>,
    max_in_flight: usize,
    /// The largest load radius the GPU has shown it can hold.
    radius_limit: i32,
    /// The load radius asked for, which the view goes back out to as room allows.
    asked: i32,
    /// When the view was last pulled in or let out for GPU memory.
    resized: Instant,
    pub stats: Stats,
}

/// Columns stay loaded this far beyond the load radius, so small movements don't thrash.
const UNLOAD_SLACK: i32 = 2;
/// The view is never pulled in closer than this for lack of GPU memory.
const MIN_RADIUS: i32 = 8;
/// How long the edge of a level takes to move most of the way out to newly loaded
/// columns, in seconds: it glides out rather than jumping a column at a time.
const BAND_EASE: f32 = 0.2;
/// How much further ahead of the finest level each coarser one is kept while there is
/// more to build than time to build it, as a multiple per level of the twice that their
/// sizes give them. The far ground is what a view is made of, and is cheap for its area.
const COARSE_LEAD: f32 = 1.5;
/// Seconds between steps back out of a view that was pulled in for lack of GPU memory.
const REGROW_SECONDS: f32 = 4.0;
/// How far beyond the coarsest level continents are simulated ahead of being needed, in
/// voxels: a few seconds of flying fast.
const PREFETCH: f32 = m(2000.0);
/// How far from the camera small plants are drawn.
pub const PLANT_REACH: f32 = m(100.0);
/// Columns within this many columns of the camera carry their small plants: the reach
/// of the plants, plus a margin so they are ready before they come into it.
const PLANT_COLUMNS: i32 = (PLANT_REACH / CHUNK as f32) as i32 + 3;
/// Roughly what one column takes on the GPU, for sizing the mesh buffer up front.
const COLUMN_BYTES: u64 = 130 << 10;
/// Roughly how much of that the coarse rings add, as a share of the full-size columns.
const RINGS_SHARE: f64 = 1.35;
/// Room reserved beyond that, for rugged or densely wooded land whose meshes run
/// larger than average. Growing later means a stall while everything is copied.
const HEADROOM: f64 = 1.5;

impl Streamer {
    pub fn new(gpu: &Gpu, world: Arc<GameWorld>, radius: i32) -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .saturating_sub(2)
            .max(1);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("chunk-{i}"))
            .start_handler(|_| crate::threads::background())
            .build()
            .expect("thread pool");
        let (tx, rx) = channel();
        let expected = (std::f64::consts::PI * (radius * radius) as f64 * (1.0 + RINGS_SHARE) * HEADROOM) as u64 * COLUMN_BYTES;
        Self {
            world,
            models: Arc::default(),
            pool,
            tx,
            rx,
            columns: HashMap::new(),
            bare: HashSet::new(),
            stale: HashSet::new(),
            epoch: 0,
            arena: VertexArena::new(gpu, "chunk arena", expected, 4 * size_of::<Vertex>() as u64),
            cascades: HashMap::new(),
            springs: HashMap::new(),
            surf: HashMap::new(),
            lamps: HashMap::new(),
            growing: HashMap::new(),
            pending: HashSet::new(),
            wanted: Vec::new(),
            waiting: Vec::new(),
            waits: channel(),
            retried: Instant::now(),
            held: None,
            upload_cost: UploadCost::default(),
            progressed: Instant::now(),
            hung: false,
            shown: [0.0; LEVELS],
            last_update: None,
            center: None,
            focus: Arc::new(Focus {
                cx: AtomicI32::new(0),
                cz: AtomicI32::new(0),
                radius: AtomicI32::new(radius),
            }),
            max_in_flight: threads * 3,
            radius_limit: i32::MAX,
            asked: radius,
            resized: Instant::now(),
            stats: Stats::default(),
        }
    }

    pub fn radius(&self) -> i32 {
        self.focus.radius.load(Ordering::Relaxed)
    }

    pub fn set_radius(&mut self, radius: i32) {
        self.asked = radius;
        let radius = radius.min(self.radius_limit);
        if radius != self.radius() {
            self.focus.radius.store(radius, Ordering::Relaxed);
            self.center = None; // force a rebuild of the wanted list
        }
    }

    /// For each level, the horizontal distance from the camera out to which it is drawn,
    /// in voxels: a level is drawn from the previous level's distance to its own. Beyond
    /// the last, the far view covers for terrain not loaded yet.
    pub fn bands(&self) -> [f32; LEVELS] {
        self.shown
    }

    /// For each level, the horizontal distance from the camera out to which it, or a
    /// finer level, is fully loaded, in voxels.
    fn loaded_bands(&self) -> [f32; LEVELS] {
        let mut reached = [0.0; LEVELS];
        if self.center.is_none() {
            return reached;
        }
        let radius = self.radius();
        let mut inside = 0.0f32;
        for level in 0..LEVELS as u8 {
            let s = step(level);
            // A column being rebuilt with its plants is still there, so it is no gap; nor
            // is one missing from under the finer levels. And starting from the edge that
            // walking uncovers keeps the boundary still as the camera crosses columns,
            // rather than pulsing in and out.
            let nearest_missing = self
                .pending
                .iter()
                .chain(&self.wanted)
                .chain(&self.waiting)
                .filter(|c| c.0 == level && !self.columns.contains_key(*c))
                .map(|c| self.focus.distance(*c))
                .filter(|d| (*d + s) * CHUNK as f32 >= inside)
                .fold(reach(level, radius) - s * std::f32::consts::SQRT_2, f32::min);
            // The camera can be anywhere in its column, and columns are square.
            let edge = ((nearest_missing - 1.5 * s) * CHUNK as f32).max(0.0);
            inside = edge.max(inside);
            reached[level as usize] = inside;
        }
        reached
    }

    /// Moves the edges of the levels toward what is loaded: in at once, as what is gone
    /// cannot be drawn, and out smoothly.
    fn follow_bands(&mut self, dt: f32) {
        let loaded = self.loaded_bands();
        let ease = 1.0 - (-dt / BAND_EASE).exp();
        let mut inside = 0.0f32;
        for (shown, loaded) in self.shown.iter_mut().zip(loaded) {
            // The last voxels are closed up outright, or the edge would creep for ever.
            let eased = *shown + (loaded - *shown) * ease;
            *shown = if loaded - eased < 2.0 { loaded } else { eased }.min(loaded).max(inside);
            inside = *shown;
        }
    }

    /// A line on how far loading has got, for the log of a timed run.
    pub fn progress(&self) -> String {
        let count = |level: u8, cols: &mut dyn Iterator<Item = &Col>| cols.filter(|c| c.0 == level).count();
        let levels: Vec<String> = (0..LEVELS as u8)
            .map(|l| format!("{}+{}q+{}p", count(l, &mut self.columns.keys()), count(l, &mut self.wanted.iter()), count(l, &mut self.pending.iter())))
            .collect();
        let bands = self.bands().map(|b| (b / CHUNK as f32).round());
        format!("radius {}, columns loaded+queued+building by level {}, bands {bands:?} columns, meshes {} of {} MiB, {} waiting for a continent", self.radius(), levels.join(" "), self.stats.mesh_bytes >> 20, self.arena.capacity_bytes() >> 20, self.waiting.len())
    }

    pub fn is_idle(&self) -> bool {
        self.wanted.is_empty() && self.pending.is_empty() && self.waiting.is_empty()
    }

    /// If loading has stopped, a report of where: nothing has arrived for
    /// [`wait_limit`] while there were columns to build. Then each column being built
    /// with the phase it is in, and those queued or waiting.
    pub fn stalled(&self) -> Option<String> {
        let idle = self.progressed.elapsed();
        if self.is_idle() || idle < wait_limit() {
            return None;
        }
        let busy = CHUNK_WATCH.busy();
        let mut lines: Vec<String> = busy.iter().map(|(t, col, phase, secs)| format!("chunk-{t}: column {col:?} in {phase} for {secs:.1} s")).collect();
        let queued: Vec<&Col> = self.pending.iter().filter(|c| !busy.iter().any(|b| b.1 == **c)).collect();
        lines.push(format!("{} more sent to the pool and not started: {:?}", queued.len(), queued.iter().take(16).collect::<Vec<_>>()));
        lines.push(format!("{} waiting for a continent or its skylines: {:?}", self.waiting.len(), self.waiting.iter().take(16).collect::<Vec<_>>()));
        Some(format!("nothing loaded for {:.1} s; {}; {}", idle.as_secs_f32(), self.progress(), lines.join("; ")))
    }

    /// The loaded columns, each its chunks.
    pub fn columns(&self) -> impl Iterator<Item = &[GpuChunk]> {
        self.columns.values().map(Vec::as_slice)
    }

    /// The chunks of one loaded column of `level`, at `(x, z)` in columns of that level.
    pub fn column(&self, level: u8, x: i32, z: i32) -> Option<&[GpuChunk]> {
        self.columns.get(&(level, x, z)).map(Vec::as_slice)
    }

    /// The buffer every chunk's vertices live in.
    pub fn vertices(&self) -> &wgpu::Buffer {
        self.arena.buffer()
    }

    /// Cascade lips within `radius` voxels of `pos` (horizontally), from loaded columns.
    pub fn cascades_near(&self, pos: DVec3, radius: f32) -> impl Iterator<Item = &Cascade> {
        let r = (radius / CHUNK as f32).ceil() as i32 + 1;
        let (cx, cz) = ((pos.x / CHUNK as f64).floor() as i32, (pos.z / CHUNK as f64).floor() as i32);
        let p = pos.as_vec3();
        (-r..=r)
            .flat_map(move |dz| (-r..=r).map(move |dx| (0, cx + dx, cz + dz)))
            .filter_map(move |col| self.cascades.get(&col))
            .flatten()
            .filter(move |c| (c.pos.x - p.x).hypot(c.pos.z - p.z) <= radius)
    }

    /// Surf on rock within `radius` voxels of `pos` (horizontally), from loaded columns.
    pub fn surf_near(&self, pos: DVec3, radius: f32) -> impl Iterator<Item = &Surf> {
        let r = (radius / CHUNK as f32).ceil() as i32 + 1;
        let (cx, cz) = ((pos.x / CHUNK as f64).floor() as i32, (pos.z / CHUNK as f64).floor() as i32);
        let p = pos.as_vec3();
        (-r..=r)
            .flat_map(move |dz| (-r..=r).map(move |dx| (0, cx + dx, cz + dz)))
            .filter_map(move |col| self.surf.get(&col))
            .flatten()
            .filter(move |s| (s.pos.x - p.x).hypot(s.pos.z - p.z) <= radius)
    }

    /// Spring pools within `radius` voxels of `pos` (horizontally), from loaded columns.
    pub fn springs_near(&self, pos: DVec3, radius: f32) -> impl Iterator<Item = &SpringMark> {
        let r = (radius / CHUNK as f32).ceil() as i32 + 1;
        let (cx, cz) = ((pos.x / CHUNK as f64).floor() as i32, (pos.z / CHUNK as f64).floor() as i32);
        let p = pos.as_vec3();
        (-r..=r)
            .flat_map(move |dz| (-r..=r).map(move |dx| (0, cx + dx, cz + dz)))
            .filter_map(move |col| self.springs.get(&col))
            .flatten()
            .filter(move |s| (s.pos.x - p.x).hypot(s.pos.z - p.z) <= radius)
    }

    /// Lantern voxels within `radius` voxels of `pos` (horizontally), from loaded columns.
    pub fn lamps_near(&self, pos: DVec3, radius: f32) -> impl Iterator<Item = IVec3> + '_ {
        let r = (radius / CHUNK as f32).ceil() as i32 + 1;
        let (cx, cz) = ((pos.x / CHUNK as f64).floor() as i32, (pos.z / CHUNK as f64).floor() as i32);
        (-r..=r)
            .flat_map(move |dz| (-r..=r).map(move |dx| (0, cx + dx, cz + dz)))
            .filter_map(move |col| self.lamps.get(&col))
            .flatten()
            .copied()
            .filter(move |p| ((p.x as f64 - pos.x).hypot(p.z as f64 - pos.z)) <= radius as f64)
    }

    /// What grows in the voxel columns of the square from `(x0, z0)`, `span` each way,
    /// that can be gathered: the bloom or cap of a flower or mushroom, berries, gorse
    /// blossom, a reed's head, each as the material it is made of and the voxel it is
    /// in. Only from columns loaded with their plants, so it names what is really there.
    pub fn growing_in(&self, x0: i32, z0: i32, span: i32) -> impl Iterator<Item = (IVec3, voxel::Voxel)> + '_ {
        let (c0, c1) = ((x0.div_euclid(CHUNK), z0.div_euclid(CHUNK)), ((x0 + span - 1).div_euclid(CHUNK), (z0 + span - 1).div_euclid(CHUNK)));
        (c0.1..=c1.1)
            .flat_map(move |cz| (c0.0..=c1.0).map(move |cx| (0, cx, cz)))
            .filter_map(move |col| self.growing.get(&col))
            .flatten()
            .copied()
            .filter(move |(p, _)| (x0..x0 + span).contains(&p.x) && (z0..z0 + span).contains(&p.z))
    }

    /// Call once per frame. Uploads finished columns for about `upload_ms` at most.
    pub fn update(&mut self, gpu: &Gpu, cam: DVec3, upload_ms: f32) {
        let center = (
            (cam.x / CHUNK as f64).floor() as i32,
            (cam.z / CHUNK as f64).floor() as i32,
        );
        self.stats.f_rebuild_ms = 0.0;
        self.stats.f_received = 0;
        let bytes_before = self.stats.mesh_bytes;
        let capacity_before = self.arena.capacity_bytes();
        if self.center != Some(center) {
            let t = Instant::now();
            self.center = Some(center);
            self.focus.cx.store(center.0, Ordering::Relaxed);
            self.focus.cz.store(center.1, Ordering::Relaxed);
            self.rebuild_wanted(center);
            self.stats.f_rebuild_ms = t.elapsed().as_secs_f32() * 1000.0;
            self.prefetch(cam);
        }
        self.requeue();
        // The year or season has turned, or a boon been granted (#207).
        if self.world.epoch() != self.epoch {
            self.epoch = self.world.epoch();
            self.refresh();
        }

        while self.pending.len() < self.max_in_flight {
            let Some(col) = self.wanted.pop() else { break };
            self.pending.insert(col);
            let plants = col.0 == 0 && in_plant_range(col, center, PLANT_COLUMNS + 1);
            let (world, models, tx, focus) = (self.world.clone(), self.models.clone(), self.tx.clone(), self.focus.clone());
            let waits = self.waits.0.clone();
            self.pool.spawn(move || {
                // A job never waits on a continent or its skylines: it hands the column
                // back to be asked for again once they are ready. Waiting would hold up
                // the worker, and could leave it waiting on work it was itself to do.
                CHUNK_WATCH.set(col, watch::CHECK);
                if focus.in_range(col, UNLOAD_SLACK) && !ready_to_build(&world, col) {
                    let _ = waits.send(col);
                    CHUNK_WATCH.idle();
                    return;
                }
                CHUNK_WATCH.set(col, watch::BUILD);
                let epoch = world.epoch();
                let mut result = build_column(&world, &models, &focus, col, plants);
                result.epoch = epoch;
                CHUNK_WATCH.set(col, watch::SEND);
                if result.marks.unready {
                    let _ = waits.send(col);
                } else {
                    let _ = tx.send(result);
                }
                CHUNK_WATCH.idle();
            });
        }

        while let Ok(col) = self.waits.1.try_recv() {
            self.pending.remove(&col);
            self.waiting.push(col);
        }
        let began = Instant::now();
        let mut uploaded = 0;
        loop {
            let spent = began.elapsed().as_secs_f32() * 1000.0;
            if spent >= upload_ms {
                break;
            }
            let result = match self.held.take() {
                Some(result) => result,
                None => match self.rx.try_recv() {
                    Ok(result) => result,
                    Err(_) => break,
                },
            };
            // The budget is checked against what the column will take too, not only
            // between columns: one that would run past it waits for the next frame,
            // unless nothing has gone up this frame yet, so that loading always moves.
            let bytes = result.chunks.as_ref().map_or(0, |m| size_of_val(m.verts.as_slice())) as f32;
            if uploaded > 0 && spent + self.upload_cost.predict(bytes) > upload_ms {
                self.held = Some(result);
                break;
            }
            uploaded += 1;
            let t = Instant::now();
            self.stats.f_received += 1;
            self.progressed = Instant::now();
            self.pending.remove(&result.col);
            let in_range = self.focus.in_range(result.col, UNLOAD_SLACK);
            match result.chunks {
                Some(meshes) if in_range => {
                    let s = &mut self.stats;
                    s.gen_ms += (result.gen_ms - s.gen_ms) * 0.05;
                    s.mesh_ms += (result.mesh_ms - s.mesh_ms) * 0.05;
                    let b = &mut s.built[result.col.0 as usize];
                    *b = (b.0 + 1, b.1 + result.gen_ms, b.2 + result.mesh_ms);
                    let Some(chunks) = self.upload_column(gpu, result.col, meshes, result.marks) else {
                        // Out of GPU memory. The rest can wait until the view has shrunk.
                        self.shrink_view();
                        break;
                    };
                    if let Some(old) = self.columns.insert(result.col, chunks) {
                        release(&mut self.arena, &old);
                        self.forget(&old);
                    }
                    if result.planted {
                        self.bare.remove(&result.col);
                    } else {
                        self.bare.insert(result.col);
                    }
                    // Begun before the year turned: shown, and made again.
                    if result.epoch == self.epoch {
                        self.stale.remove(&result.col);
                    } else if changes_with_years(&self.world, result.col) && self.stale.insert(result.col) {
                        self.wanted.push(result.col);
                    }
                    if !result.cascades.is_empty() {
                        self.cascades.insert(result.col, result.cascades);
                    }
                    if !result.springs.is_empty() {
                        self.springs.insert(result.col, result.springs);
                    }
                    if !result.surf.is_empty() {
                        self.surf.insert(result.col, result.surf);
                    }
                    if result.lamps.is_empty() {
                        self.lamps.remove(&result.col);
                    } else {
                        self.lamps.insert(result.col, result.lamps);
                    }
                    if result.growing.is_empty() {
                        self.growing.remove(&result.col);
                    } else {
                        self.growing.insert(result.col, result.growing);
                    }
                }
                // Skipped by the worker but wanted again by now: put it back in the queue.
                None if self.focus.in_range(result.col, 0) => self.wanted.push(result.col),
                _ => {}
            }
            self.upload_cost.learn(bytes, t.elapsed().as_secs_f32() * 1000.0, upload_ms);
        }
        self.stats.f_upload_ms = began.elapsed().as_secs_f32() * 1000.0;
        self.stats.f_bytes = self.stats.mesh_bytes.saturating_sub(bytes_before);
        self.stats.f_grown = self.arena.capacity_bytes().saturating_sub(capacity_before);
        if self.is_idle() {
            (self.progressed, self.hung) = (Instant::now(), false);
        } else if !self.hung && let Some(report) = self.stalled() {
            log::error!("terrain loading hung: {report}");
            self.hung = true;
        }
        self.regrow_view();
        let now = Instant::now();
        let dt = self.last_update.map_or(f32::INFINITY, |t| (now - t).as_secs_f32());
        self.last_update = Some(now);
        self.follow_bands(dt);
        self.stats.columns = self.columns.len();
        self.stats.queued = self.wanted.len();
        self.stats.in_flight = self.pending.len();
        self.stats.arena_bytes = self.arena.capacity_bytes();
    }

    /// Builds again the column the voxel column `(x, z)` stands in, as soon as may be:
    /// something on it has been picked, or has grown back. What is there stays until
    /// the new one is ready.
    pub fn replant(&mut self, x: i32, z: i32) {
        let col = (0, x.div_euclid(CHUNK), z.div_euclid(CHUNK));
        if self.columns.contains_key(&col) && !self.wanted.contains(&col) {
            self.wanted.push(col);
        }
    }

    /// Wants again every loaded column a settlement or its fields reach, at every level,
    /// as what is built and grown there may have changed with the year or the season
    /// (#207). What is there stays until the new is ready; they come after anything
    /// missing, nearest first, as columns wanted again for their plants do.
    fn refresh(&mut self) {
        let began = Instant::now();
        let queued: HashSet<Col> = self.wanted.iter().copied().collect();
        let world = &self.world;
        let stale: Vec<Col> = self.columns.keys().copied().filter(|&col| changes_with_years(world, col)).collect();
        for &col in &stale {
            // One being made now is judged by the epoch its job began in when it comes.
            if self.pending.contains(&col) {
                continue;
            }
            if self.stale.insert(col) && !queued.contains(&col) {
                self.wanted.push(col);
            }
        }
        sort_wanted(&mut self.wanted, &self.columns, &self.focus);
        log::info!("the year has turned: {} of {} columns to make again, found in {:.2} ms", stale.len(), self.columns.len(), began.elapsed().as_secs_f32() * 1000.0);
    }

    /// Blocks until everything in range is loaded (used for screenshots). If loading
    /// stops (see [`Streamer::stalled`]), says where and exits the process with a
    /// failure, rather than hang.
    pub fn wait_idle(&mut self, gpu: &Gpu, cam: DVec3) {
        let began = Instant::now();
        log::info!("stage: waiting for the terrain around {:.0} {:.0}", cam.x, cam.z);
        loop {
            self.update(gpu, cam, f32::INFINITY);
            if self.is_idle() {
                self.follow_bands(f32::INFINITY);
                break;
            }
            // `update` has said where.
            if self.hung {
                log::error!("hung waiting for the terrain: giving up");
                std::process::exit(3);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        log::info!("stage: terrain loaded after {:.2} s, {} columns", began.elapsed().as_secs_f32(), self.columns.len());
    }

    /// Asks again for the columns handed back to wait whose continent and skylines are
    /// ready now, a few times a second.
    fn requeue(&mut self) {
        if self.waiting.is_empty() || self.retried.elapsed().as_secs_f32() < 0.1 {
            return;
        }
        self.retried = Instant::now();
        let (world, focus) = (&self.world, &self.focus);
        let mut ready = Vec::new();
        self.waiting.retain(|&col| {
            if !focus.in_range(col, 0) {
                return false;
            }
            let now = ready_to_build(world, col);
            if now {
                ready.push(col);
            }
            !now
        });
        self.wanted.extend(ready);
    }

    /// Has the continents within reach of the coarsest level, and a margin beyond,
    /// simulated ahead of being needed, on a thread of their own (see
    /// `GameWorld::continent_soon`).
    fn prefetch(&self, cam: DVec3) {
        let r = (reach(LEVELS as u8 - 1, self.radius()) * CHUNK as f32 + PREFETCH) as i32;
        let (x, z) = (cam.x.floor() as i32, cam.z.floor() as i32);
        let here = worldgen::macro_layout::cell_of(x, z);
        let (lo, hi) = (worldgen::macro_layout::cell_of(x - r, z - r), worldgen::macro_layout::cell_of(x + r, z + r));
        // The camera's own first: they are made in the order asked.
        self.world.continent_soon(here.0, here.1);
        for mz in lo.1..=hi.1 {
            for mx in lo.0..=hi.0 {
                self.world.continent_soon(mx, mz);
            }
        }
    }

    fn rebuild_wanted(&mut self, center: (i32, i32)) {
        let r = self.radius();
        let focus = self.focus.clone();
        let before = self.columns.len();
        let arena = &mut self.arena;
        self.columns.retain(|c, chunks| {
            let keep = focus.in_range(*c, UNLOAD_SLACK);
            if !keep {
                release(arena, chunks);
            }
            keep
        });
        self.cascades.retain(|c, _| focus.in_range(*c, UNLOAD_SLACK));
        self.springs.retain(|c, _| focus.in_range(*c, UNLOAD_SLACK));
        self.surf.retain(|c, _| focus.in_range(*c, UNLOAD_SLACK));
        self.lamps.retain(|c, _| focus.in_range(*c, UNLOAD_SLACK));
        self.growing.retain(|c, _| focus.in_range(*c, UNLOAD_SLACK));
        self.bare.retain(|c| focus.in_range(*c, UNLOAD_SLACK));
        self.stale.retain(|c| focus.in_range(*c, UNLOAD_SLACK));
        if self.columns.len() != before {
            self.recount();
        }

        // Those waiting are wanted again below if they still are, and wait again if so.
        self.waiting.clear();
        self.wanted.clear();
        for level in 0..LEVELS as u8 {
            let s = step(level) as i32;
            let (cx, cz) = (center.0.div_euclid(s), center.1.div_euclid(s));
            // A column of this level counts by its middle, so reach one further each way.
            let span = (reach(level, r) / step(level)).ceil() as i32 + 1;
            for dx in -span..=span {
                for dz in -span..=span {
                    let col = (level, cx + dx, cz + dz);
                    if !focus.in_range(col, 0) || self.pending.contains(&col) {
                        continue;
                    }
                    // A column that has come within reach of its plants is built again with them.
                    let incomplete = !self.columns.contains_key(&col) || (self.bare.contains(&col) && in_plant_range(col, center, PLANT_COLUMNS));
                    // Or out of date since the year turned (#207).
                    let incomplete = incomplete || self.stale.contains(&col);
                    if incomplete {
                        self.wanted.push(col);
                    }
                }
            }
        }
        // Each level is built outward at its own scale and the coarser ones a little
        // sooner still, so that they keep well ahead of the camera rather than waiting
        // for the finest to finish: at speed it never does, and they would never start.
        // Columns only wanted again for their plants come after everything missing.
        sort_wanted(&mut self.wanted, &self.columns, &focus);
    }

    /// Uploads a whole column, or nothing at all if the GPU cannot hold it. The column
    /// goes up as one span of the arena and one write, which each chunk's meshes are
    /// parts of: a write each made a column cost up to a dozen, every one with a
    /// staging buffer of its own and a walk of the arena's free list.
    fn upload_column(&mut self, gpu: &Gpu, col: Col, mesh: ColumnMesh, marks: Marks) -> Option<Vec<GpuChunk>> {
        let span = if mesh.verts.is_empty() { None } else { Some(self.arena.add(gpu, &mesh.verts)?) };
        self.stats.quads += span.map_or(0, |s| s.quads as u64);
        self.stats.mesh_bytes += size_of_val(mesh.verts.as_slice()) as u64;
        self.stats.chunks += mesh.chunks.len();
        let mut offset = 0;
        let mut part = |quads: u32| {
            let at = offset;
            offset += quads;
            (quads > 0).then(|| span.expect("vertices to be part of").part(at, quads))
        };
        let chunks = mesh
            .chunks
            .iter()
            .map(|c| GpuChunk {
                level: col.0,
                pos: IVec3::new(col.1, c.cy, col.2),
                opaque: part(c.opaque),
                water: part(c.water),
                faces: c.faces,
                biomes: marks.biomes,
                skylines: marks.skylines,
                slopes: marks.slopes,
                hollows: marks.hollows,
            })
            .collect();
        Some(chunks)
    }

    /// Pulls the view in after running out of GPU memory, which unloads the outer
    /// columns to make room, and stops it being pushed back out.
    fn shrink_view(&mut self) {
        let now = self.radius();
        let next = (now - (now / 8).max(1)).max(MIN_RADIUS);
        self.radius_limit = next;
        self.resized = Instant::now();
        if next < now {
            log::warn!("out of GPU memory: load radius reduced from {now} to {next}");
            self.focus.radius.store(next, Ordering::Relaxed);
            self.center = None; // force a rebuild of the wanted list
        }
    }

    /// Lets a view that was pulled in back out a column at a time, once the meshes loaded
    /// leave room to spare: what filled the GPU was the land there, dense forest say, and
    /// the view should not stay small for the rest of the session on its account.
    fn regrow_view(&mut self) {
        let roomy = self.stats.mesh_bytes * 10 < self.arena.capacity_bytes() * 7;
        if self.radius_limit < self.asked && roomy && self.is_idle() && self.resized.elapsed().as_secs_f32() > REGROW_SECONDS {
            self.radius_limit += 1;
            self.resized = Instant::now();
            self.focus.radius.store(self.radius_limit, Ordering::Relaxed);
            self.center = None; // force a rebuild of the wanted list
        }
    }

    /// Takes replaced chunks out of the statistics.
    fn forget(&mut self, chunks: &[GpuChunk]) {
        let s = &mut self.stats;
        s.chunks = s.chunks.saturating_sub(chunks.len());
        for span in chunks.iter().flat_map(|c| c.opaque.iter().chain(&c.water)) {
            s.quads = s.quads.saturating_sub(span.quads as u64);
            s.mesh_bytes = s.mesh_bytes.saturating_sub(span.quads as u64 * 4 * size_of::<Vertex>() as u64);
        }
    }

    fn recount(&mut self) {
        let (mut chunks, mut quads) = (0, 0u64);
        for c in self.columns.values().flatten() {
            chunks += 1;
            quads += c.opaque.as_ref().map_or(0, |m| m.quads as u64);
            quads += c.water.as_ref().map_or(0, |m| m.quads as u64);
        }
        self.stats.chunks = chunks;
        self.stats.quads = quads;
        self.stats.mesh_bytes = quads * 4 * size_of::<Vertex>() as u64;
    }
}

/// The lit voxels (lanterns, embers) in a column's chunks, in world voxels.
/// The parts of the small plants that can be gathered, each once for the voxel column
/// it stands in (the highest of its kind there): see [`Streamer::growing_in`].
fn gatherable(plants: &[voxel::mesh::PlantBox]) -> Vec<(IVec3, voxel::Voxel)> {
    use worldgen::materials as mat;
    static BLOOMS: std::sync::OnceLock<Vec<voxel::Voxel>> = std::sync::OnceLock::new();
    let blooms = BLOOMS.get_or_init(|| features::plants::Flower::ALL.iter().map(|f| f.petals()).collect());
    let mut found: HashMap<(i32, i32, voxel::Voxel), i32> = HashMap::new();
    for p in plants {
        let wanted = match p.voxel {
            // A reed's head is a fat one; the same brown is the eye of a small flower.
            mat::REED_HEAD => p.hi[0] - p.lo[0] >= 2 && p.hi[2] - p.lo[2] >= 2,
            v => features::borne(v) || blooms.contains(&v),
        };
        if wanted {
            let at = IVec3::from_array(p.lo).div_euclid(IVec3::splat(CELLS));
            let y = found.entry((at.x, at.z, p.voxel)).or_insert(at.y);
            *y = (*y).max(at.y);
        }
    }
    let mut out: Vec<(IVec3, voxel::Voxel)> = found.into_iter().map(|((x, z, v), y)| (IVec3::new(x, y, z), v)).collect();
    out.sort_unstable_by_key(|(p, v)| (p.x, p.z, *v));
    out
}

/// The voxels that lanterns finer than a voxel burn in: on a post, hung in a tree, set on
/// a table (#210). Not the glass of a lit window, which is the lamp or the fire behind it,
/// nor the embers of a home's fire, which the hearths light (light.rs) as the household
/// keeps it.
fn lit_parts(plants: &[voxel::mesh::PlantBox]) -> Vec<IVec3> {
    let mut out: Vec<IVec3> = plants
        .iter()
        .filter(|p| p.voxel == worldgen::materials::LANTERN)
        .map(|p| (IVec3::from_array(p.lo) + IVec3::from_array(p.hi)).div_euclid(IVec3::splat(2 * CELLS)))
        .collect();
    out.sort_unstable_by_key(|p| p.to_array());
    out.dedup();
    out
}

fn lamp_voxels(chunks: &[(i32, voxel::PaddedChunk)], col: Col, mats: &voxel::Materials) -> Vec<IVec3> {
    use voxel::PAD;
    let lit: Vec<bool> = (0..mats.len()).map(|i| mats.get(i as voxel::Voxel).emissive).collect();
    let mut out = Vec::new();
    // Nearly every chunk holds nothing lit, and is passed over a run of voxels at a time
    // by asking only whether any is in the ranges of the lit materials. There are two,
    // split at the widest gap between lit ids: lanterns and embers, and the glass of a lit
    // window added at the end of the palette, which one range would stretch over nearly
    // every material.
    let ids: Vec<usize> = (0..lit.len()).filter(|&i| lit[i]).collect();
    let Some(&first) = ids.first() else { return out };
    let cut = (1..ids.len()).max_by_key(|&k| ids[k] - ids[k - 1]).unwrap_or(ids.len());
    let (a, a_span) = (first as voxel::Voxel, (ids[cut - 1] - first) as voxel::Voxel);
    let (b, b_span) = if cut < ids.len() { (ids[cut] as voxel::Voxel, (ids[ids.len() - 1] - ids[cut]) as voxel::Voxel) } else { (a, a_span) };
    let in_range = |run: &[voxel::Voxel]| run.iter().fold(false, |any, &v| any | (v.wrapping_sub(a) <= a_span) | (v.wrapping_sub(b) <= b_span));
    for (cy, chunk) in chunks {
        let voxels = chunk.voxels();
        if !voxels.chunks(256).any(in_range) {
            continue;
        }
        for (i, &v) in voxels.iter().enumerate() {
            if !lit[v as usize] {
                continue;
            }
            // Index order is (x * PAD + z) * PAD + y, with a one-voxel border.
            let (y, z, x) = (i % PAD, (i / PAD) % PAD, i / (PAD * PAD));
            if (1..=CHUNK as usize).contains(&x) && (1..=CHUNK as usize).contains(&z) && (1..=CHUNK as usize).contains(&y) {
                out.push(IVec3::new(col.1 * CHUNK + x as i32 - 1, cy * CHUNK + y as i32 - 1, col.2 * CHUNK + z as i32 - 1));
            }
        }
    }
    out
}

/// The order columns are asked for in, the most pressing last (see `rebuild_wanted`).
fn wanted_key(c: &Col, columns: &HashMap<Col, Vec<GpuChunk>>, focus: &Focus) -> std::cmp::Reverse<i64> {
    let replant = if columns.contains_key(c) { 1 << 40 } else { 0 };
    let lead = step(c.0) * COARSE_LEAD.powi(c.0 as i32);
    std::cmp::Reverse((focus.distance(*c) / lead * 16.0) as i64 + replant)
}

/// Sorts `wanted` by [`wanted_key`]. Up to 3 x 51 x 51 columns are sorted each time the
/// camera crosses into another column, and the key, with its square root and its hash
/// lookup, worked out on every comparison took 6-8 ms. So each key is worked out once.
/// The pairs are sorted by the same unstable sort on the same keys, which moves them
/// exactly as it moved the columns, so equal keys come out in the order they did.
fn sort_wanted(wanted: &mut Vec<Col>, columns: &HashMap<Col, Vec<GpuChunk>>, focus: &Focus) {
    let mut keyed: Vec<(std::cmp::Reverse<i64>, Col)> = wanted.iter().map(|c| (wanted_key(c, columns, focus), *c)).collect();
    keyed.sort_unstable_by_key(|k| k.0);
    wanted.clear();
    wanted.extend(keyed.into_iter().map(|k| k.1));
}

fn in_plant_range(col: Col, center: (i32, i32), columns: i32) -> bool {
    let (dx, dz) = (col.1 - center.0, col.2 - center.1);
    dx * dx + dz * dz <= columns * columns
}

fn release(arena: &mut VertexArena, chunks: &[GpuChunk]) {
    for span in chunks.iter().flat_map(|c| c.opaque.iter().chain(&c.water)) {
        arena.remove(*span);
    }
}

/// For each chunk of a column (in order of height, with no gaps), which of its padded
/// columns have something opaque or water in a chunk above it: those voxels never see
/// the sky, so no snow settles on them.
fn roofs(chunks: &[(i32, voxel::PaddedChunk)], mats: &voxel::Materials) -> Vec<Vec<bool>> {
    let mut out = vec![Vec::new(); chunks.len()];
    let mut covered = vec![false; voxel::PAD * voxel::PAD];
    for (i, (_, chunk)) in chunks.iter().enumerate().rev() {
        out[i] = covered.clone();
        cover_columns(chunk, mats, &mut covered);
    }
    out
}

fn build_column(world: &GameWorld, models: &lod::Models, focus: &Focus, col: Col, plants: bool) -> ColumnResult {
    if !focus.in_range(col, UNLOAD_SLACK) {
        return ColumnResult::skipped(col);
    }
    if col.0 > 0 {
        return build_coarse_column(world, models, col);
    }
    let t0 = Instant::now();
    // Growing the small plants is most of the work of a column: not for one too far
    // away to show them.
    let output = if plants { world.generate_column(col.1, col.2) } else { world.generate_column_bare(col.1, col.2) };
    let t1 = Instant::now();
    let roofs = roofs(&output.chunks, world.materials());
    // From the top down, so that falling water carries on from each chunk into the next.
    let mut falls = Falls::default();
    let mut chunks: Vec<(i32, ChunkMesh)> = output
        .chunks
        .iter()
        .zip(&roofs)
        .rev()
        .map(|((cy, chunk), roof)| {
            let wash = wash_map(chunk, world.materials(), *cy, &output.wash);
            let mut mesh = mesh_chunk_under_sky(chunk, world.materials(), &output.currents, roof, &wash, &mut falls);
            let origin = [col.1 * CHUNK * CELLS, *cy * CHUNK * CELLS, col.2 * CHUNK * CELLS];
            // Run even with no plants: it also records where each face group ends.
            let inside = output.plants.iter().filter(|p| p.lo[1].div_euclid(CHUNK * CELLS) == *cy);
            add_plants(&mut mesh, inside, chunk, origin, world.materials(), roof);
            // Each tree's leaves go on its own date.
            let corner = [col.1 * CHUNK, *cy * CHUNK, col.2 * CHUNK];
            let mut tags = features::LeafTags::new(world.library(), world.materials(), &output.trees, IVec3::from_array(corner));
            tag_trees(&mut mesh, corner, |q| tags.tag(IVec3::from_array(q)));
            // The tufts grow as the grass of the column they stand in.
            tag_sward(&mut mesh, corner, |q| {
                let (px, pz) = ((q[0] - corner[0] + 1) as usize, (q[2] - corner[2] + 1) as usize);
                output.wash.get(px * PAD + pz).map_or(0, |w| w.2)
            });
            (*cy, mesh)
        })
        .filter(|(_, mesh)| !mesh.is_empty())
        .collect();
    chunks.reverse();
    let t2 = Instant::now();
    let mut lamps = lamp_voxels(&output.chunks, col, world.materials());
    lamps.extend(lit_parts(&output.plants));
    let growing = gatherable(&output.plants);
    ColumnResult {
        cascades: output.cascades,
        springs: output.springs,
        surf: output.surf,
        lamps,
        growing,
        gen_ms: (t1 - t0).as_secs_f32() * 1000.0,
        mesh_ms: (t2 - t1).as_secs_f32() * 1000.0,
        ..ColumnResult::new(col, Marks::of(world, col), Some(chunks), plants)
    }
}

/// A column of one of the coarse rings: no plants, cascades or spray this far out.
fn build_coarse_column(world: &GameWorld, models: &lod::Models, col: Col) -> ColumnResult {
    build_coarse_column_with(world, models, col, false)
}

/// [`build_coarse_column`], finding the features as `lod::generate_with` is told to.
fn build_coarse_column_with(world: &GameWorld, models: &lod::Models, col: Col, every_feature: bool) -> ColumnResult {
    let t0 = Instant::now();
    let (chunks, trees, wash) = lod::generate_with(world, models, col.0, col.1, col.2, every_feature);
    let t1 = Instant::now();
    // Trunks in coarse cells, for giving each tree's leaves its own date: here simply the
    // nearest tree's, as coarse cells are too big to say exactly.
    let step = 1 << col.0;
    let trunks: Vec<(IVec3, u8)> = trees.iter().map(|p| (p.pos.div_euclid(IVec3::splat(step)), features::tree_tag(p.pos))).collect();
    let roofs = roofs(&chunks, world.materials());
    let mut falls = Falls::default();
    let mut meshes: Vec<(i32, ChunkMesh)> = chunks
        .iter()
        .zip(&roofs)
        .rev()
        .map(|((cy, chunk), roof)| {
            let wash = wash_map(chunk, world.materials(), *cy, &wash);
            let mut mesh = mesh_chunk_under_sky(chunk, world.materials(), &[], roof, &wash, &mut falls);
            tag_trees(&mut mesh, [col.1 * CHUNK, *cy * CHUNK, col.2 * CHUNK], |q| {
                trunks
                    .iter()
                    .min_by_key(|(t, _)| (t.x - q[0]).pow(2) + (t.z - q[2]).pow(2))
                    .map_or(0, |t| t.1)
            });
            (*cy, mesh)
        })
        .filter(|(_, mesh)| !mesh.is_empty())
        .collect();
    meshes.reverse();
    let t2 = Instant::now();
    ColumnResult {
        gen_ms: (t1 - t0).as_secs_f32() * 1000.0,
        mesh_ms: (t2 - t1).as_secs_f32() * 1000.0,
        // Coarse columns never need building again with plants.
        ..ColumnResult::new(col, Marks::of(world, col), Some(meshes), true)
    }
}

/// The phases a chunk job goes through, as [`CHUNK_WATCH`] names them.
mod watch {
    pub const CHECK: u64 = 1;
    pub const BUILD: u64 = 2;
    pub const MARKS: u64 = 3;
    pub const SEND: u64 = 4;
}

/// What each chunk worker is doing.
static CHUNK_WATCH: Watch = Watch::new(&["idle", "checking its continent is ready", "generating and meshing", "marks", "sending"]);

/// What each worker of a pool is doing, so that a load that stops can say where: for
/// each thread, the column (or square) it is on, and the phase it is in and since when.
/// Two relaxed stores a phase; read only to report.
pub(crate) struct Watch {
    names: &'static [&'static str],
    at: [AtomicU64; WATCHED],
    phase: [AtomicU64; WATCHED],
}

const WATCHED: usize = 64;

impl Watch {
    /// `names` names the phases, the first being idle.
    pub(crate) const fn new(names: &'static [&'static str]) -> Self {
        Self { names, at: [const { AtomicU64::new(0) }; WATCHED], phase: [const { AtomicU64::new(0) }; WATCHED] }
    }

    /// The calling pool worker is now in `phase` on `(level, x, z)`.
    pub(crate) fn set(&self, (level, x, z): (u8, i32, i32), phase: u64) {
        let Some(i) = rayon::current_thread_index().filter(|&i| i < WATCHED) else { return };
        self.at[i].store(((x as u32 as u64) << 32) | z as u32 as u64, Ordering::Relaxed);
        self.phase[i].store(((level as u64) << 60) | (phase << 52) | (watch_ms() & ((1 << 52) - 1)), Ordering::Relaxed);
    }

    /// The calling pool worker is done with its job.
    pub(crate) fn idle(&self) {
        if let Some(i) = rayon::current_thread_index().filter(|&i| i < WATCHED) {
            self.phase[i].store(0, Ordering::Relaxed);
        }
    }

    /// Where each busy worker is: its thread, its column, the phase's name, and the
    /// seconds it has been in it.
    pub(crate) fn busy(&self) -> Vec<(usize, (u8, i32, i32), &'static str, f32)> {
        let now = watch_ms();
        (0..WATCHED)
            .filter_map(|i| {
                let p = self.phase[i].load(Ordering::Relaxed);
                let phase = ((p >> 52) & 0xff) as usize;
                if phase == 0 {
                    return None;
                }
                let at = self.at[i].load(Ordering::Relaxed);
                let col = ((p >> 60) as u8, (at >> 32) as u32 as i32, at as u32 as i32);
                let secs = now.saturating_sub(p & ((1 << 52) - 1)) as f32 / 1000.0;
                Some((i, col, self.names.get(phase).copied().unwrap_or("?"), secs))
            })
            .collect()
    }
}

fn watch_ms() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// How long a wait for loading may go with nothing arriving before it is taken for hung:
/// `WILLOW_WAIT_LIMIT` seconds, or 90.
pub(crate) fn wait_limit() -> std::time::Duration {
    let secs = std::env::var("WILLOW_WAIT_LIMIT").ok().and_then(|s| s.parse::<f32>().ok()).unwrap_or(90.0);
    std::time::Duration::from_secs_f32(secs.max(0.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use worldgen::{continent::SimConfig, features::plants::Flower};

    /// The chunk columns of a small world's land, a scattering of them.
    fn land(world: &GameWorld) -> Vec<(i32, i32)> {
        let c = world.continent(0, 0);
        let cs = c.cell_size() as i32;
        (0..c.size * c.size)
            .step_by(53)
            .filter(|&i| !c.ocean[i] && c.height[i] > 4.0)
            .map(|i| (((i % c.size) as i32 * cs).div_euclid(CHUNK), ((i / c.size) as i32 * cs).div_euclid(CHUNK)))
            .collect()
    }

    /// The columns wanted come out of the sort with each key worked out once in exactly
    /// the order sorting with the key worked out on every comparison gave them, equal
    /// keys and all.
    #[test]
    fn wanted_columns_sort_into_the_same_order_as_they_did() {
        for (radius, (cx, cz)) in [(24, (0, 0)), (25, (1000, -37)), (12, (-5, 3)), (40, (77, 77))] {
            let focus = Focus { cx: AtomicI32::new(cx), cz: AtomicI32::new(cz), radius: AtomicI32::new(radius) };
            let mut wanted = Vec::new();
            let mut columns = HashMap::new();
            for level in 0..LEVELS as u8 {
                let s = step(level) as i32;
                let span = (reach(level, radius) / step(level)).ceil() as i32 + 1;
                for dx in -span..=span {
                    for dz in -span..=span {
                        let col = (level, cx.div_euclid(s) + dx, cz.div_euclid(s) + dz);
                        if !focus.in_range(col, 0) {
                            continue;
                        }
                        // Some loaded already, being wanted again for their plants.
                        if (dx * 7 + dz * 3).rem_euclid(5) == 0 {
                            columns.insert(col, Vec::new());
                        }
                        wanted.push(col);
                    }
                }
            }
            let mut before = wanted.clone();
            let t = Instant::now();
            before.sort_unstable_by_key(|c| wanted_key(c, &columns, &focus));
            let old_ms = t.elapsed().as_secs_f32() * 1000.0;
            let t = Instant::now();
            sort_wanted(&mut wanted, &columns, &focus);
            let new_ms = t.elapsed().as_secs_f32() * 1000.0;
            println!("radius {radius}: {} columns sorted in {old_ms:.2} ms before, {new_ms:.2} ms now", wanted.len());
            assert!(wanted.len() > 1000);
            assert_eq!(wanted, before, "radius {radius} at {cx},{cz}");
        }
    }

    /// The quick way of finding a coarse column's trees gives the very same meshes as
    /// finding every feature and keeping the tall ones, on land of every kind.
    #[test]
    fn coarse_columns_mesh_the_same_found_the_quick_way() {
        let world = GameWorld::with_config(3, SimConfig { size: 256 });
        let models = lod::Models::default();
        let (mut columns, mut quads, mut trees) = (0, 0, 0);
        for (i, (cx, cz)) in land(&world).into_iter().enumerate().step_by(3) {
            let level = 1 + (i % 2) as u8;
            let col = (level, cx >> level, cz >> level);
            let mesh = |every| {
                let r = build_coarse_column_with(&world, &models, col, every);
                let m = r.chunks.expect("built");
                let parts: Vec<_> = m.chunks.iter().map(|c| (c.cy, c.opaque, c.water, c.faces)).collect();
                (bytemuck::cast_slice::<Vertex, u8>(&m.verts).to_vec(), parts)
            };
            let (quick, every) = (mesh(false), mesh(true));
            assert!(quick == every, "column {col:?} meshes differently found the quick way");
            columns += 1;
            quads += quick.0.len() / (4 * size_of::<Vertex>());
            trees += lod::generate(&world, &models, col.0, col.1, col.2).1.len();
            if columns >= 40 {
                break;
            }
        }
        assert!(columns >= 20 && quads > 0, "only {columns} columns, {quads} quads compared");
        assert!(trees > 0, "no trees in the columns compared");
    }

    #[test]
    fn the_flowers_the_world_names_are_there_to_gather_and_nothing_picked_is() {
        let world = GameWorld::with_config(3, SimConfig { size: 256 });
        let (mut named, mut there) = (0, 0);
        let mut kinds: HashSet<Flower> = HashSet::new();
        let mut found: HashSet<Flower> = HashSet::new();
        let mut borne = 0;
        for (cx, cz) in land(&world) {
            let growing = gatherable(&world.generate_column(cx, cz).plants);
            let flowers = world.flowers_in(cx * CHUNK, cz * CHUNK, CHUNK);
            for ((x, z), f) in &flowers {
                named += 1;
                kinds.insert(*f);
                if growing.iter().any(|(p, v)| p.x == *x && p.z == *z && *v == f.petals()) {
                    there += 1;
                    found.insert(*f);
                }
            }
            // Picking a column takes what it bore, and its flower, and leaves the rest.
            let fruit: Vec<_> = growing.iter().filter(|(p, v)| features::borne(*v) && p.x.div_euclid(CHUNK) == cx && p.z.div_euclid(CHUNK) == cz).take(3).copied().collect();
            let picked: Vec<(i32, i32)> = fruit.iter().map(|(p, _)| (p.x, p.z)).chain(flowers.iter().take(3).map(|(at, _)| *at)).collect();
            if !picked.is_empty() {
                for &(x, z) in &picked {
                    world.pick(x, z);
                }
                let after = gatherable(&world.generate_column(cx, cz).plants);
                assert!(after.iter().all(|(p, _)| !picked.contains(&(p.x, p.z))), "something still grows on a picked column of {cx},{cz}");
                assert!(after.len() + picked.len() * 4 >= growing.len(), "picking {} columns took {} things", picked.len(), growing.len() - after.len());
                for &(x, z) in &picked {
                    world.regrow(x, z);
                }
                assert_eq!(gatherable(&world.generate_column(cx, cz).plants), growing, "what was picked did not grow back as it was");
                borne += fruit.len();
            }
            if named > 1500 && borne > 0 {
                break;
            }
        }
        assert!(named > 300, "only {named} flowers named");
        // Nearly every flower named is really there (a boulder sits on the odd one), and
        // every kind named is somewhere found.
        assert!(there * 100 >= named * 90, "{there} of {named} flowers named are there");
        let missing: Vec<_> = kinds.difference(&found).collect();
        assert!(missing.is_empty(), "never found growing: {missing:?}");
        assert!(borne > 0, "nothing that bears berries, blossom or reed heads was met");
    }
}
