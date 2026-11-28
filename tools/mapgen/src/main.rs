//! Renders a continent's simulation output to PNG maps, for judging world generation
//! without running the game.

use std::{path::PathBuf, time::Instant};

use anyhow::{Context, Result, bail};
use image::{Rgb, RgbImage};
use worldgen::{
    biome::Biome,
    continent::{self, Continent, NO_LAKE, SimConfig},
    macro_layout::{MACRO_SIZE, cell_desc},
};

const USAGE: &str = "\
usage: mapgen [options]
  --seed N           world seed (default 1)
  --cell MX,MZ       macro-cell to generate (default 0,0)
  --size N           simulation grid size, power of two (default 1024)
  --out DIR          output directory (default maps)
  --zoom CX,CZ,SPAN  also render a close-up centred on cell CX,CZ, SPAN cells wide
  --px N             output image size in pixels (default 1024)
  --poi              list points of interest with world voxel coordinates
  --atlas MX,MZ,N    instead, render NxN macro-cells from MX,MZ stitched together
  --cell-px N        pixels per macro-cell in an atlas (default 200)
  --farms K,K,..     also draw the fields about these settlements (by index; -1 for
                     the first hamlet, village and town), a pixel to a voxel";

struct Options {
    seed: u32,
    cell: (i32, i32),
    size: usize,
    out: PathBuf,
    zoom: Option<(f32, f32, f32)>,
    px: u32,
    poi: bool,
    atlas: Option<(i32, i32, i32)>,
    cell_px: u32,
    farms: Vec<i32>,
}

fn parse_args() -> Result<Options> {
    let mut o = Options {
        seed: 1,
        cell: (0, 0),
        size: 1024,
        out: "maps".into(),
        zoom: None,
        px: 1024,
        poi: false,
        atlas: None,
        cell_px: 200,
        farms: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().with_context(|| format!("{a} needs a value"));
        let nums = |s: String| -> Result<Vec<f32>> {
            s.split(',')
                .map(|p| p.trim().parse::<f32>().with_context(|| format!("bad number in '{s}'")))
                .collect()
        };
        match a.as_str() {
            "--seed" => o.seed = value()?.parse()?,
            "--cell" => {
                let v = nums(value()?)?;
                if v.len() != 2 {
                    bail!("--cell needs MX,MZ");
                }
                o.cell = (v[0] as i32, v[1] as i32);
            }
            "--size" => o.size = value()?.parse()?,
            "--out" => o.out = value()?.into(),
            "--zoom" => {
                let v = nums(value()?)?;
                if v.len() != 3 {
                    bail!("--zoom needs CX,CZ,SPAN");
                }
                o.zoom = Some((v[0], v[1], v[2]));
            }
            "--px" => o.px = value()?.parse()?,
            "--poi" => o.poi = true,
            "--atlas" => {
                let v = nums(value()?)?;
                if v.len() != 3 {
                    bail!("--atlas needs MX,MZ,N");
                }
                o.atlas = Some((v[0] as i32, v[1] as i32, v[2] as i32));
            }
            "--cell-px" => o.cell_px = value()?.parse()?,
            "--farms" => o.farms = nums(value()?)?.into_iter().map(|v| v as i32).collect(),
            "--help" | "-h" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => bail!("unknown argument '{other}'\n{USAGE}"),
        }
    }
    Ok(o)
}

/// A square window onto the continent grid, in cell coordinates.
#[derive(Clone, Copy)]
struct View {
    x0: f32,
    z0: f32,
    span: f32,
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// Piecewise-linear colour ramp over `(value, colour)` stops.
fn ramp(stops: &[(f32, [f32; 3])], v: f32) -> [f32; 3] {
    if v <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        if v <= pair[1].0 {
            let t = (v - pair[0].0) / (pair[1].0 - pair[0].0);
            return lerp3(pair[0].1, pair[1].1, t);
        }
    }
    stops[stops.len() - 1].1
}

const LAND_RAMP: [(f32, [f32; 3]); 7] = [
    (0.0, [176.0, 190.0, 128.0]),
    (25.0, [124.0, 168.0, 96.0]),
    (90.0, [96.0, 146.0, 84.0]),
    (180.0, [142.0, 150.0, 96.0]),
    (280.0, [150.0, 128.0, 100.0]),
    (400.0, [150.0, 146.0, 144.0]),
    (520.0, [244.0, 244.0, 248.0]),
];
const SEA_RAMP: [(f32, [f32; 3]); 3] = [
    (-80.0, [28.0, 62.0, 112.0]),
    (-20.0, [50.0, 110.0, 160.0]),
    (0.0, [92.0, 170.0, 196.0]),
];
const WATER: [f32; 3] = [44.0, 112.0, 196.0];

fn sample(c: &Continent, field: &[f32], x: f32, z: f32) -> f32 {
    let max = (c.size - 1) as f32;
    let (fx, fz) = ((x - 0.5).clamp(0.0, max), (z - 0.5).clamp(0.0, max));
    let (x0, z0) = (fx as usize, fz as usize);
    let (x1, z1) = ((x0 + 1).min(c.size - 1), (z0 + 1).min(c.size - 1));
    let (tx, tz) = (fx.fract(), fz.fract());
    let a = field[z0 * c.size + x0] + (field[z0 * c.size + x1] - field[z0 * c.size + x0]) * tx;
    let b = field[z1 * c.size + x0] + (field[z1 * c.size + x1] - field[z1 * c.size + x0]) * tx;
    a + (b - a) * tz
}

#[derive(Clone, Copy, PartialEq)]
enum Layer {
    /// Land coloured by elevation.
    Elevation,
    /// Land coloured by biome.
    Biome,
    /// Land coloured by rainfall, dry (tan) to wet (deep blue-green).
    Rain,
}

const RAIN_RAMP: [(f32, [f32; 3]); 4] = [
    (0.1, [226.0, 204.0, 150.0]),
    (0.7, [196.0, 206.0, 120.0]),
    (1.3, [96.0, 170.0, 110.0]),
    (2.6, [30.0, 96.0, 130.0]),
];

/// Shaded relief with lakes and the river network drawn on top.
fn render_relief(c: &Continent, view: View, px: u32, layer: Layer) -> RgbImage {
    let mut img = RgbImage::new(px, px);
    let scale = view.span / px as f32; // cells per pixel
    let cell = c.cell_size();
    for py in 0..px {
        for pxi in 0..px {
            let x = view.x0 + (pxi as f32 + 0.5) * scale;
            let z = view.z0 + (py as f32 + 0.5) * scale;
            let h = sample(c, &c.height, x, z);
            let (ix, iz) = (
                (x as usize).min(c.size - 1),
                (z as usize).min(c.size - 1),
            );
            let i = iz * c.size + ix;
            let color = if c.ocean[i] {
                ramp(&SEA_RAMP, h)
            } else if c.lake[i] != NO_LAKE {
                WATER
            } else {
                // Light from the north-west, as on a printed relief map.
                // Differences over a cell either way, one-sided at the grid's edge: a
                // centred difference there would read the clamped edge as flat and
                // draw a line along every border a range crosses.
                let (lo, hi) = (0.5, c.size as f32 - 0.5);
                let (x0, x1) = ((x - 1.0).max(lo), (x + 1.0).min(hi));
                let (z0, z1) = ((z - 1.0).max(lo), (z + 1.0).min(hi));
                let gx = (sample(c, &c.height, x1, z) - sample(c, &c.height, x0, z)) / ((x1 - x0).max(0.5) * cell);
                let gz = (sample(c, &c.height, x, z1) - sample(c, &c.height, x, z0)) / ((z1 - z0).max(0.5) * cell);
                let n = {
                    let (nx, ny, nz) = (-gx * 2.5, 1.0, -gz * 2.5);
                    let len = (nx * nx + ny * ny + nz * nz).sqrt();
                    (nx / len, ny / len, nz / len)
                };
                let light = (-0.5f32, 0.62, -0.6);
                let shade = (n.0 * light.0 + n.1 * light.1 + n.2 * light.2).clamp(0.0, 1.0);
                let base = match layer {
                    Layer::Elevation => ramp(&LAND_RAMP, h),
                    Layer::Biome => Biome::from_u8(c.biome[i]).map_color().map(|v| v as f32),
                    Layer::Rain => ramp(&RAIN_RAMP, c.rain[i]),
                };
                base.map(|v| v * (0.45 + 0.95 * shade))
            };
            img.put_pixel(pxi, py, Rgb(color.map(|v| v.clamp(0.0, 255.0) as u8)));
        }
    }

    // Rivers: a line from each carrying cell to the cell it drains into.
    let to_px = |cx: f32, cz: f32| ((cx - view.x0) / scale, (cz - view.z0) / scale);
    let (lo_x, hi_x) = (view.x0 - 2.0, view.x0 + view.span + 2.0);
    let (lo_z, hi_z) = (view.z0 - 2.0, view.z0 + view.span + 2.0);
    for z in 0..c.size {
        for x in 0..c.size {
            let i = z * c.size + x;
            let q = c.discharge[i];
            if c.ocean[i] || q < MIN_RIVER {
                continue;
            }
            let (fx, fz) = (x as f32 + 0.5, z as f32 + 0.5);
            if fx < lo_x || fx > hi_x || fz < lo_z || fz > hi_z {
                continue;
            }
            let r = c.rcv[i] as usize;
            let (rx, rz) = ((r % c.size) as f32 + 0.5, (r / c.size) as f32 + 0.5);
            let width_px = Continent::river_width(q) / c.sim_cell_size() / scale;
            // Thin streams are drawn fainter rather than thinner than a pixel.
            let alpha = (width_px / 0.6).clamp(0.25, 1.0);
            let radius = (width_px * 0.5).max(0.5);
            let (a, b) = (to_px(fx, fz), to_px(rx, rz));
            let steps = ((b.0 - a.0).hypot(b.1 - a.1) * 2.0).ceil().max(1.0) as i32;
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                let (cx, cy) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let rr = radius.ceil() as i32;
                for dy in -rr..=rr {
                    for dx in -rr..=rr {
                        let (qx, qy) = (cx as i32 + dx, cy as i32 + dy);
                        if qx < 0 || qy < 0 || qx >= px as i32 || qy >= px as i32 {
                            continue;
                        }
                        if ((dx * dx + dy * dy) as f32).sqrt() > radius + 0.3 {
                            continue;
                        }
                        let p = img.get_pixel_mut(qx as u32, qy as u32);
                        for k in 0..3 {
                            p.0[k] = (p.0[k] as f32 + (WATER[k] - p.0[k] as f32) * alpha) as u8;
                        }
                    }
                }
            }
        }
    }
    draw_trails(c, view, scale, &mut img);
    img
}

/// Trails as thin dark lines, with a coloured dot per landmark.
fn draw_trails(c: &Continent, view: View, scale: f32, img: &mut RgbImage) {
    let cell = c.cell_size();
    let px = img.width() as i32;
    let to_px = |x: f32, z: f32| (((x / cell - view.x0) / scale) as i32, ((z / cell - view.z0) / scale) as i32);
    let dot = |x: i32, z: i32, r: i32, color: [u8; 3], img: &mut RgbImage| {
        for dz in -r..=r {
            for dx in -r..=r {
                let (qx, qz) = (x + dx, z + dz);
                if qx >= 0 && qz >= 0 && qx < px && qz < px && dx * dx + dz * dz <= r * r {
                    img.put_pixel(qx as u32, qz as u32, Rgb(color));
                }
            }
        }
    };
    // Coloured by how used each stretch is: roads dark red and broad, tracks brown,
    // footpaths dark, faint traces pale and broken.
    use worldgen::trails::build::{TrailClass, class_of};
    for (line, widths) in c.trails.lines.iter().zip(&c.trails.line_widths) {
        for (k, (p, w)) in line.iter().zip(widths).enumerate() {
            let (x, z) = to_px(p.x, p.y);
            let (r, color) = match class_of(*w) {
                TrailClass::Road => (1, [150, 30, 20]),
                TrailClass::Track => (1, [120, 72, 30]),
                TrailClass::Footpath => (0, [56, 38, 24]),
                TrailClass::Trace if k % 2 == 0 => (0, [235, 225, 200]),
                TrailClass::Trace => continue,
            };
            dot(x, z, r, color, img);
        }
    }
    // Bridges: stone ones as a red ring, timber ones as a small yellow dot.
    for x in &c.trails.crossings {
        let (px, pz) = to_px(x.x as f32, x.z as f32);
        match x.kind {
            worldgen::trails::CrossingKind::Arch => {
                dot(px, pz, 4, [200, 20, 20], img);
                dot(px, pz, 2, [255, 255, 255], img);
            }
            worldgen::trails::CrossingKind::Log | worldgen::trails::CrossingKind::Plank => dot(px, pz, 2, [250, 210, 40], img),
            worldgen::trails::CrossingKind::Stones => {}
        }
    }
    for s in &c.trails.sites {
        let (x, z) = to_px(s.x as f32, s.z as f32);
        dot(x, z, 4, [20, 20, 20], img);
        dot(x, z, 3, s.kind.map_color(), img);
    }
    draw_settlements(c, view, scale, img);
}

/// Settlements as squares sized and coloured by kind (a hamlet a small pale dot, a great
/// town a large crimson square with a ring), each hamlet joined to the village or town it
/// grew from by a pale line, and river partners by a dashed blue one.
fn draw_settlements(c: &Continent, view: View, scale: f32, img: &mut RgbImage) {
    use worldgen::settlements::Kind;
    let cell = c.cell_size();
    let px = img.width() as i32;
    let to_px = |x: f32, z: f32| (((x / cell - view.x0) / scale) as i32, ((z / cell - view.z0) / scale) as i32);
    let mut put = |x: i32, z: i32, color: [u8; 3], img: &mut RgbImage| {
        if x >= 0 && z >= 0 && x < px && z < px {
            img.put_pixel(x as u32, z as u32, Rgb(color));
        }
    };
    let line = |a: (i32, i32), b: (i32, i32), color: [u8; 3], dash: bool, img: &mut RgbImage, put: &mut dyn FnMut(i32, i32, [u8; 3], &mut RgbImage)| {
        let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
        for s in 0..=steps {
            if dash && (s / 4) % 2 == 1 {
                continue;
            }
            let t = s as f32 / steps as f32;
            put(a.0 + ((b.0 - a.0) as f32 * t).round() as i32, a.1 + ((b.1 - a.1) as f32 * t).round() as i32, color, img);
        }
    };
    let list = &c.trails.settlements;
    for s in list {
        let a = to_px(s.x as f32, s.z as f32);
        if let Some(p) = s.parent {
            line(a, to_px(list[p].x as f32, list[p].z as f32), [245, 240, 225], false, img, &mut put);
        }
        for &p in &s.partners {
            line(a, to_px(list[p].x as f32, list[p].z as f32), [20, 70, 230], true, img, &mut put);
        }
    }
    for s in list {
        let (x, z) = to_px(s.x as f32, s.z as f32);
        let half: i32 = match s.kind {
            Kind::Hamlet => 2,
            Kind::Village => 3,
            Kind::LargeVillage => 4,
            Kind::Town => 5,
            Kind::GreatTown => 6,
        };
        for dz in -half - 1..=half + 1 {
            for dx in -half - 1..=half + 1 {
                let edge = dx.abs() > half || dz.abs() > half;
                put(x + dx, z + dz, if edge { [15, 15, 15] } else { s.kind.map_color() }, img);
            }
        }
        if s.kind == Kind::GreatTown {
            let r = half + 4;
            for k in 0..64 {
                let a = k as f32 / 64.0 * std::f32::consts::TAU;
                put(x + (a.cos() * r as f32).round() as i32, z + (a.sin() * r as f32).round() as i32, [15, 15, 15], img);
            }
        }
    }
}

/// Length of trail in each traffic class, and crossings by kind.
fn print_trail_stats(c: &Continent) {
    use worldgen::trails::build::class_of;
    let mut km = std::collections::BTreeMap::new();
    for (line, widths) in c.trails.lines.iter().zip(&c.trails.line_widths) {
        for pair in line.windows(2).zip(widths) {
            let len = (pair.0[1] - pair.0[0]).length() / worldgen::scale::VOXELS_PER_METRE / 1000.0;
            *km.entry(format!("{:?}", class_of(*pair.1))).or_insert(0.0f32) += len;
        }
    }
    let classes: Vec<String> = km.iter().map(|(k, v)| format!("{k} {v:.1} km")).collect();
    let mut kinds = std::collections::BTreeMap::new();
    for x in &c.trails.crossings {
        *kinds.entry(format!("{:?}", x.kind)).or_insert(0) += 1;
    }
    println!("  trails: {}   crossings: {kinds:?}", classes.join(", "));
    let mut markers = std::collections::BTreeMap::new();
    for (kind, _) in &c.trails.markers {
        *markers.entry(format!("{kind:?}")).or_insert(0) += 1;
    }
    println!("  beside the trails: {markers:?}, lanterns {}", c.trails.lanterns.len());
}

/// How many settlements of each kind, with their people, wells and partners.
fn print_settlement_stats(c: &Continent) {
    use worldgen::settlements::Kind;
    let list = &c.trails.settlements;
    let count = |k: Kind| list.iter().filter(|s| s.kind == k).count();
    let kinds: Vec<String> = Kind::ALL.iter().map(|&k| format!("{} {}", count(k), k.word())).collect();
    let people: u32 = list.iter().map(|s| s.people as u32).sum();
    let wells: u32 = list.iter().map(|s| s.wells as u32).sum();
    let partners = list.iter().map(|s| s.partners.len()).sum::<usize>() / 2;
    let absorbed = list.iter().filter(|s| s.port.is_some()).count() + list.iter().filter(|s| s.shrine.is_some()).count();
    println!(
        "  settlements: {}; {people} people, {wells} wells, {partners} river pairs, {absorbed} landmarks taken in",
        kinds.join(", ")
    );
}

/// Smallest discharge drawn as a stream.
const MIN_RIVER: f32 = 24.0;

/// How each biome lies on the land: its share to a tenth of a percent, how many patches
/// it comes in, the area-weighted mean patch (the size of patch a walker on that biome is
/// typically standing in), and how much of it lies in specks under a tenth of a square
/// kilometre. Patches join across the four sides of a cell.
fn print_patches(c: &Continent, counts: &[usize], land: usize) {
    let (w, n) = (c.size, c.size * c.size);
    let km2 = c.sim_cell_size() * c.sim_cell_size() / 1e6;
    let mut seen = vec![false; n];
    let mut patches: Vec<Vec<usize>> = vec![Vec::new(); Biome::ALL.len()];
    let mut stack = Vec::new();
    for start in 0..n {
        if seen[start] || c.ocean[start] {
            continue;
        }
        let b = c.biome[start];
        let mut size = 0;
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, z) = (i % w, i / w);
            let mut visit = |j: usize| {
                if !seen[j] && !c.ocean[j] && c.biome[j] == b {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 { visit(i - 1); }
            if x + 1 < w { visit(i + 1); }
            if z > 0 { visit(i - w); }
            if z + 1 < w { visit(i + w); }
        }
        patches[b as usize].push(size);
    }
    for &b in Biome::ALL.iter() {
        let total = counts[b as usize];
        if total == 0 {
            continue;
        }
        let p = &patches[b as usize];
        let weighted = p.iter().map(|&s| s as f64 * s as f64).sum::<f64>() / total as f64 * km2 as f64;
        let specks = p.iter().filter(|&&s| (s as f32 * km2) < 0.1).sum::<usize>() as f32 / total as f32 * 100.0;
        let walkable = p.iter().filter(|&&s| (s as f32 * km2) >= 0.5).count();
        println!(
            "  patch {:<13} {:5.1}%  {:6} patches, {:4} of 0.5 km2+, weighted mean {:7.2} km2, specks {:4.1}%",
            format!("{b:?}"),
            total as f32 / land as f32 * 100.0,
            p.len(),
            walkable,
            weighted,
            specks
        );
    }
}

fn print_stats(c: &Continent) {
    let n = c.size * c.size;
    let land: Vec<usize> = (0..n).filter(|&i| !c.ocean[i]).collect();
    if land.is_empty() {
        println!("  all ocean");
        return;
    }
    let max_h = land.iter().map(|&i| c.height[i]).fold(f32::MIN, f32::max);
    let mean_h = land.iter().map(|&i| c.height[i]).sum::<f32>() / land.len() as f32;
    let lakes = land.iter().filter(|&&i| c.lake[i] != NO_LAKE).count();
    let streams = land.iter().filter(|&&i| c.discharge[i] >= MIN_RIVER).count();
    let max_q = land.iter().map(|&i| c.discharge[i]).fold(0.0, f32::max);
    let mut heights: Vec<f32> = land.iter().map(|&i| c.height[i]).collect();
    heights.sort_unstable_by(f32::total_cmp);
    let pct = |p: f32| heights[((heights.len() - 1) as f32 * p) as usize];
    println!(
        "  land {:.0}% of cell, {:.0} km2   height mean {mean_h:.0}, median {:.0}, p90 {:.0}, p99 {:.0}, max {max_h:.0}",
        land.len() as f32 / n as f32 * 100.0,
        land.len() as f32 * c.sim_cell_size() * c.sim_cell_size() / 1e6,
        pct(0.5),
        pct(0.9),
        pct(0.99),
    );
    let mut counts = [0usize; Biome::ALL.len()];
    for &i in &land {
        counts[c.biome[i] as usize] += 1;
    }
    let mut shares: Vec<(Biome, f32)> = Biome::ALL
        .iter()
        .map(|&b| (b, counts[b as usize] as f32 / land.len() as f32 * 100.0))
        .filter(|&(_, share)| share >= 0.5)
        .collect();
    shares.sort_by(|a, b| b.1.total_cmp(&a.1));
    let shares: Vec<String> = shares.iter().map(|(b, s)| format!("{b:?} {s:.0}%")).collect();
    println!("  biomes: {}", shares.join(", "));
    print_patches(c, &counts, land.len());
    let rains: Vec<f32> = land.iter().map(|&i| c.rain[i]).collect();
    println!(
        "  rain min {:.2}, max {:.2}",
        rains.iter().copied().fold(f32::MAX, f32::min),
        rains.iter().copied().fold(f32::MIN, f32::max)
    );
    println!(
        "  lake cells {lakes} ({:.2}% of land)   stream cells {streams} ({:.1}% of land)   largest river: discharge {max_q:.0}, width {:.0} voxels",
        lakes as f32 / land.len() as f32 * 100.0,
        streams as f32 / land.len() as f32 * 100.0,
        Continent::river_width(max_q),
    );
}

/// Points along the trails every 200 m or so, with what the trail is like there: its
/// class, the biome, the ground under it and how steeply it climbs, for finding views of
/// paths of every kind.
fn print_trail_poi(c: &Continent, seed: u32) {
    use worldgen::{surface::Sampler, trails::build::class_of};
    let local = |x: f32, z: f32| (c.desc.mx * MACRO_SIZE + x as i32, c.desc.mz * MACRO_SIZE + z as i32);
    let column = |x: f32, z: f32| Sampler::new(c, seed, x as i32, z as i32, 1).column(x as i32, z as i32);
    // A place to look at something beside a trail from: on its trail, a few metres back
    // along it, with the way to face.
    let view = |ax: i32, az: i32| {
        let (mx, mz) = (ax as f32 + 0.5, az as f32 + 0.5);
        let mut best = (f32::MAX, 0, 0);
        for (n, line) in c.trails.lines.iter().enumerate() {
            for (k, p) in line.iter().enumerate() {
                let d = (p.x - mx).hypot(p.y - mz);
                if d < best.0 {
                    best = (d, n, k);
                }
            }
        }
        let line = &c.trails.lines[best.1];
        let back = line[best.2.saturating_sub(1)];
        let (vx, vz) = local(back.x, back.y);
        let yaw = (mz - back.y).atan2(mx - back.x).to_degrees();
        format!("view {vx},{vz} yaw {yaw:.0}")
    };
    for (kind, at) in &c.trails.markers {
        let (x, z) = local(at.x as f32, at.z as f32);
        println!("  poi marker     {x},{z}  {kind:?}  {}", view(at.x, at.z));
    }
    // The lanterns, and which of them anyone has lit.
    for l in &c.trails.lanterns {
        let (x, z) = local(l.at.x, l.at.y);
        println!("  poi lantern    {x},{z}  {:?}{}  {}", l.cause, if l.lit { ", lit" } else { "" }, view(l.at.x as i32, l.at.y as i32));
    }
    // The small delights: few enough that each is worth going to see.
    for d in &c.trails.delights {
        let (x, z) = local(d.at.x as f32, d.at.z as f32);
        println!("  poi delight    {x},{z}  {:?} at {}, for {}  {}", d.kind, d.at.y, d.kind.reason(), view(d.at.x, d.at.z));
    }
    println!("  {} delights beside {} markers", c.trails.delights.len(), c.trails.markers.len());
    for (line, widths) in c.trails.lines.iter().zip(&c.trails.line_widths) {
        for k in (4..line.len().saturating_sub(4)).step_by(32) {
            let (a, b) = (column(line[k - 1].x, line[k - 1].y), column(line[k + 1].x, line[k + 1].y));
            let col = column(line[k].x, line[k].y);
            let grade = (b.ground - a.ground).abs() / (line[k + 1] - line[k - 1]).length();
            let d = line[k + 1] - line[k - 1];
            let (x, z) = local(line[k].x, line[k].y);
            println!(
                "  poi trail      {x},{z}  {:?} {:?} {:?} under {:?}, grade {grade:.2}, heading {:.0}",
                class_of(widths[k]),
                col.biome,
                col.cover,
                col.worn.map(|w| w.under),
                d.y.atan2(d.x).to_degrees()
            );
        }
    }
}

/// Lists places worth looking at, with world voxel coordinates for `game --over`.
fn print_poi(c: &Continent) {
    let n = c.size * c.size;
    let cell = c.cell_size();
    let world = |i: usize| {
        let x = c.desc.mx as f32 * MACRO_SIZE as f32 + ((i % c.size) as f32 + 0.5) * cell;
        let z = c.desc.mz as f32 * MACRO_SIZE as f32 + ((i / c.size) as f32 + 0.5) * cell;
        format!("{x:.0},{z:.0}")
    };
    let local = |x: i32, z: i32| (c.desc.mx * MACRO_SIZE + x, c.desc.mz * MACRO_SIZE + z);
    for (k, s) in c.trails.sites.iter().enumerate() {
        let (x, z) = local(s.x, s.z);
        let name = c.trails.names.site(k).map_or("", |p| p.name.as_str());
        println!("  poi site       {x},{z}  {:?}, ground {}, for {:?}  \"{name}\"", s.kind, s.y, s.reason);
    }
    // Settlements, the greatest first, with their facts: what they are, why they stand
    // there, and who they trade with.
    let list = &c.trails.settlements;
    let mut order: Vec<usize> = (0..list.len()).collect();
    order.sort_by(|&a, &b| list[b].kind.cmp(&list[a].kind).then(a.cmp(&b)));
    for k in order {
        let s = &list[k];
        let (x, z) = local(s.x, s.z);
        let name = |k: usize| c.trails.names.settlement(k).map_or("?".to_string(), |p| p.name.clone());
        let mut also = Vec::new();
        if let Some(p) = s.parent {
            also.push(format!("near {}", name(p)));
        }
        if !s.partners.is_empty() {
            also.push(format!("trades by boat with {}", s.partners.iter().map(|&p| name(p)).collect::<Vec<_>>().join(", ")));
        }
        if let Some(port) = s.port {
            also.push(format!("its port {}", c.trails.names.site(port).map_or("", |p| p.name.as_str())));
        }
        if let Some(shrine) = s.shrine {
            also.push(format!("its shrine {}", c.trails.names.site(shrine).map_or("", |p| p.name.as_str())));
        }
        println!(
            "  poi settlement {} {x},{z}  \"{}\"  for {:?}, ground {}{}; {}{}",
            s.kind.key(),
            name(k),
            s.reason,
            s.y,
            if s.coast { ", on the coast" } else { "" },
            s.summary(),
            if also.is_empty() { String::new() } else { format!("; {}", also.join("; ")) }
        );
    }
    // Every named place, with the tongue spoken there.
    for p in &c.trails.names.places {
        let (x, z) = local(p.at.x as i32, p.at.y as i32);
        println!(
            "  poi name       {x},{z}  {:<8} {:<10} {:>4.1}  {}",
            c.trails.names.tongue_at(p.at),
            p.kind.key(),
            p.importance,
            p.name
        );
    }
    for x in &c.trails.crossings {
        let (wx, wz) = local(x.x, x.z);
        let river = worldgen::trails::build::river_width_at(c, [x.x as f32, x.z as f32].into());
        println!("  poi crossing   {wx},{wz}  {:?}, span {}, river {river:.1}", x.kind, x.span);
    }
    // Tors on the moor, the great ones first.
    {
        use worldgen::features::tor;
        let cells = MACRO_SIZE / tor::CELL;
        let mut tors = Vec::new();
        for gz in c.desc.mz * cells..(c.desc.mz + 1) * cells {
            for gx in c.desc.mx * cells..(c.desc.mx + 1) * cells {
                tors.extend(tor::site(c.desc.world_seed, c, gx, gz));
            }
        }
        tors.sort_by(|a, b| (b.class as u8).cmp(&(a.class as u8)).then(b.dominance.total_cmp(&a.dominance)));
        for t in tors.iter().take(40) {
            let (x, z) = local(t.at.x as i32, t.at.y as i32);
            println!("  poi tor        {x},{z}  {:?}, {:.0} m from higher ground", t.class, t.dominance / 2.5);
        }
        // The moor's old stonework, laid out with the tors.
        let mut works = 0;
        for gz in c.desc.mz * cells..(c.desc.mz + 1) * cells {
            for gx in c.desc.mx * cells..(c.desc.mx + 1) * cells {
                for (w, p) in tor::plan(c.desc.world_seed, c, gx, gz).works {
                    works += 1;
                    if works <= 30 {
                        println!("  poi stones     {},{}  {w:?}", p.x, p.z);
                    }
                }
            }
        }
        println!("  {works} pieces of moor stonework");
    }
    let land: Vec<usize> = (0..n).filter(|&i| !c.ocean[i]).collect();
    // Highest-scoring cells that are at least `spacing` cells apart.
    let top = |mut v: Vec<(f32, usize)>, count: usize, spacing: f32| -> Vec<(f32, usize)> {
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: Vec<(f32, usize)> = Vec::new();
        for (score, i) in v {
            let far = out.iter().all(|&(_, j)| {
                let dx = (i % c.size) as f32 - (j % c.size) as f32;
                let dz = (i / c.size) as f32 - (j / c.size) as f32;
                dx.hypot(dz) > spacing
            });
            if far {
                out.push((score, i));
                if out.len() == count {
                    break;
                }
            }
        }
        out
    };

    let mouths = land
        .iter()
        .filter(|&&i| c.ocean[c.rcv[i] as usize])
        .map(|&i| (c.discharge[i], i))
        .collect();
    for (q, i) in top(mouths, 3, 60.0) {
        println!("  poi mouth      {}  width {:.0}", world(i), Continent::river_width(q));
    }

    let falls = land
        .iter()
        .filter(|&&i| c.discharge[i] > 600.0 && !c.ocean[c.rcv[i] as usize])
        .map(|&i| (c.water_level[i] - c.water_level[c.rcv[i] as usize], i))
        .collect();
    for (drop, i) in top(falls, 5, 40.0) {
        println!(
            "  poi falls      {}  drop {drop:.0}, width {:.0}, level {:.0}",
            world(i),
            Continent::river_width(c.discharge[i]),
            c.water_level[i]
        );
    }

    // Confluences: a cell whose second-largest tributary is itself a real river.
    let mut second = vec![0.0f32; n];
    let mut first = vec![0.0f32; n];
    for &i in &land {
        let (r, q) = (c.rcv[i] as usize, c.discharge[i]);
        if q > first[r] {
            second[r] = first[r];
            first[r] = q;
        } else if q > second[r] {
            second[r] = q;
        }
    }
    let joins = land.iter().map(|&i| (second[i], i)).collect();
    for (q, i) in top(joins, 3, 60.0) {
        println!(
            "  poi confluence {}  widths {:.0} + {:.0}",
            world(i),
            Continent::river_width(first[i]),
            Continent::river_width(q)
        );
    }

    // One solidly typical spot per biome: the land cell whose 9x9 surroundings are
    // most uniformly that biome, searched on a coarse stride.
    for b in Biome::ALL {
        let mut best: Option<(usize, usize)> = None;
        for z in (8..c.size - 8).step_by(6) {
            for x in (8..c.size - 8).step_by(6) {
                let i = z * c.size + x;
                if c.ocean[i] || c.biome[i] != b as u8 {
                    continue;
                }
                let same = (-4..=4i32)
                    .flat_map(|dz| (-4..=4i32).map(move |dx| (dx, dz)))
                    .filter(|&(dx, dz)| {
                        c.biome[((z as i32 + dz) as usize) * c.size + (x as i32 + dx) as usize] == b as u8
                    })
                    .count();
                if best.is_none_or(|(s, _)| same > s) {
                    best = Some((same, i));
                }
                if same == 81 {
                    break;
                }
            }
        }
        if let Some((_, i)) = best {
            println!("  poi biome      {}  {b:?}", world(i));
        }
    }

    let mut lakes: std::collections::HashMap<u32, (usize, f32, f32)> = Default::default();
    for &i in &land {
        if c.lake[i] != NO_LAKE {
            let e = lakes.entry(c.lake[i].to_bits()).or_default();
            e.0 += 1;
            e.1 += (i % c.size) as f32;
            e.2 += (i / c.size) as f32;
        }
    }
    let mut lakes: Vec<_> = lakes.into_iter().collect();
    lakes.sort_by_key(|l| std::cmp::Reverse(l.1.0));
    for (level, (count, sx, sz)) in lakes.into_iter().take(4) {
        let i = (sz / count as f32) as usize * c.size + (sx / count as f32) as usize;
        println!(
            "  poi lake       {}  {count} cells, level {:.0}",
            world(i),
            f32::from_bits(level)
        );
    }
}

/// Renders many macro-cells side by side on a coarse grid, to judge the world at scale.
fn atlas(o: &Options, (mx0, mz0, n): (i32, i32, i32)) -> Result<()> {
    let size = if o.size == 1024 { 256 } else { o.size };
    let px = o.cell_px;
    let cells: Vec<(i32, i32)> = (0..n)
        .flat_map(|z| (0..n).map(move |x| (mx0 + x, mz0 + z)))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |p| p.get()).min(8);
    let done = std::sync::Mutex::new(Vec::with_capacity(cells.len()));
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&(mx, mz)) = cells.get(k) else { break };
                    let c = continent::generate(cell_desc(o.seed, mx, mz), SimConfig { size });
                    let view = View { x0: 0.0, z0: 0.0, span: c.size as f32 };
                    let relief = render_relief(&c, view, px, Layer::Elevation);
                    let biome = render_relief(&c, view, px, Layer::Biome);
                    done.lock().unwrap().push((mx, mz, relief, biome));
                }
            });
        }
    });
    let side = px * n as u32;
    let (mut relief_img, mut biome_img) = (RgbImage::new(side, side), RgbImage::new(side, side));
    for (mx, mz, relief, biome) in done.into_inner().unwrap() {
        let (ox, oz) = (((mx - mx0) as u32) * px, ((mz - mz0) as u32) * px);
        for y in 0..px {
            for x in 0..px {
                relief_img.put_pixel(ox + x, oz + y, *relief.get_pixel(x, y));
                biome_img.put_pixel(ox + x, oz + y, *biome.get_pixel(x, y));
            }
        }
    }
    println!("atlas {n}x{n} of {size}x{size} cells in {:.1} s", t.elapsed().as_secs_f32());
    std::fs::create_dir_all(&o.out)?;
    let name = |kind: &str| o.out.join(format!("s{}_atlas_{mx0}_{mz0}_{n}_{kind}.png", o.seed));
    relief_img.save(name("relief"))?;
    biome_img.save(name("biome"))?;
    println!("  wrote {}", name("relief").display());

    // Every structure touching the atlas, once each, for finding them in the game.
    let mut seen = std::collections::HashSet::new();
    for z in 0..n {
        for x in 0..n {
            let (mx, mz) = (mx0 + x, mz0 + z);
            for s in worldgen::structures::Field::new(o.seed, mx, mz).structures() {
                if seen.insert(s.seed) {
                    let (a, b) = (s.points[0], s.points[s.points.len() - 1]);
                    println!(
                        "  {:?} length {:.0}, half-width {:.2}, amplitude {:.1}, cell {mx},{mz}: from voxel {:.0},{:.0} to {:.0},{:.0}",
                        s.kind,
                        s.length,
                        s.half_width,
                        s.amplitude,
                        a.0 * MACRO_SIZE as f64,
                        a.1 * MACRO_SIZE as f64,
                        b.0 * MACRO_SIZE as f64,
                        b.1 * MACRO_SIZE as f64
                    );
                }
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let o = parse_args()?;
    if let Some(a) = o.atlas {
        return atlas(&o, a);
    }
    let desc = cell_desc(o.seed, o.cell.0, o.cell.1);
    println!(
        "seed {} cell {:?}: {:?} {:?}, ruggedness {:.2}, temperature {:.2}, wetness {:.2}",
        o.seed, o.cell, desc.kind, desc.archetype, desc.ruggedness, desc.temperature, desc.wetness
    );
    let t = Instant::now();
    let mut c = continent::generate(desc, SimConfig { size: o.size });
    println!("  simulated {0}x{0} in {1:.2} s", o.size, t.elapsed().as_secs_f32());
    let t = Instant::now();
    c.trails = worldgen::trails::build(&c, o.seed);
    let built = t.elapsed().as_secs_f32();
    c.trails.names = worldgen::names::survey(&c, o.seed);
    // The fields about the settlements, which clear the trees as the game does.
    c.land = worldgen::settlements::farmland::influence::build(&c, o.seed);
    worldgen::settlements::farmland::farmstead::raise(&mut c, o.seed);
    println!(
        "  {} landmarks, {} settlements, {} trails, {} crossings, {} structures, {} links unrouted, in {:.2} s ({built:.2} s building, the rest naming)",
        c.trails.sites.len(),
        c.trails.settlements.len(),
        c.trails.lines.len(),
        c.trails.crossings.len(),
        c.trails.stamp_count(),
        c.trails.unlinked,
        t.elapsed().as_secs_f32()
    );
    print_trail_stats(&c);
    print_settlement_stats(&c);
    print_stats(&c);
    if o.poi {
        print_poi(&c);
        print_trail_poi(&c, o.seed);
    }

    std::fs::create_dir_all(&o.out)?;
    let name = |kind: &str| o.out.join(format!("s{}_{}_{}_{kind}.png", o.seed, o.cell.0, o.cell.1));
    let full = View {
        x0: 0.0,
        z0: 0.0,
        span: c.size as f32,
    };
    for (kind, layer) in [("relief", Layer::Elevation), ("biome", Layer::Biome), ("rain", Layer::Rain)] {
        let path = name(kind);
        render_relief(&c, full, o.px, layer).save(&path)?;
        println!("  wrote {}", path.display());
    }
    if let Some((cx, cz, span)) = o.zoom {
        let view = View {
            x0: cx - span * 0.5,
            z0: cz - span * 0.5,
            span,
        };
        let path = name("zoom");
        render_relief(&c, view, o.px, Layer::Biome).save(&path)?;
        println!("  wrote {}", path.display());
    }
    if !o.farms.is_empty() {
        use worldgen::settlements::Kind;
        let list = &c.trails.settlements;
        let mut chosen: Vec<usize> = o.farms.iter().filter(|&&k| k >= 0).map(|&k| k as usize).filter(|&k| k < list.len()).collect();
        use worldgen::settlements::farmland::{ditch, paddy};
        for (k, (s, f)) in list.iter().zip(&c.land.farms).enumerate() {
            println!("  settlement {k} at {},{}: {:?} {:?} {:?}, {} people{}{}", s.x, s.z, s.kind, s.age, s.region, s.people, if paddy::grows(f) { ", grows rice" } else { "" }, if ditch::drains(f) { ", drains its wet ground" } else { "" });
        }
        if o.farms.contains(&-1) {
            // The first of each size, so the same three are drawn before and after a change.
            for kind in [Kind::Hamlet, Kind::Village, Kind::Town] {
                chosen.extend(list.iter().position(|s| s.kind == kind));
            }
        }
        for k in chosen {
            let path = o.out.join(format!("s{}_{}_{}_farm{k}.png", o.seed, o.cell.0, o.cell.1));
            render_farm(&c, o.seed, k).save(&path)?;
            println!("  wrote {}", path.display());
        }
    }
    Ok(())
}

/// The fields about settlement `k`, a pixel to a voxel, each coloured by its crop with its
/// boundaries dark, the houses' ground grey, the ways brown and the water blue; and how
/// the land lies, printed: how far out the fields go, how much is ploughed, and in how
/// many pieces it lies.
fn render_farm(c: &Continent, seed: u32, k: usize) -> RgbImage {
    use worldgen::settlements::farmland::{Crop, plot};
    use worldgen::surface::{Cover, Sampler};
    let s = &c.trails.settlements[k];
    let farm = &c.land.farms[k];
    let half = (farm.radius + farm.reach * 1.3) as i32 + 16;
    let (x0, z0) = (s.x - half, s.z - half);
    let n = 2 * half;
    let sampler = Sampler::new(c, seed, x0, z0, n);
    let crop_color = |crop: Crop| -> [u8; 3] {
        match crop {
            Crop::Wheat => [222, 196, 92],
            Crop::Barley => [232, 218, 150],
            Crop::Rye => [184, 172, 112],
            Crop::Roots => [64, 112, 52],
            Crop::Flax => [160, 150, 210],
            Crop::Vines => [128, 84, 116],
            Crop::Olives => [128, 136, 84],
            Crop::Orchard => [96, 156, 72],
            Crop::Ploughed => [124, 88, 58],
            Crop::Fallow => [196, 176, 128],
            Crop::Hay => [160, 206, 96],
            Crop::Pasture => [116, 176, 84],
            Crop::Rough => [140, 146, 96],
            Crop::Coppice => [62, 98, 52],
            Crop::Paddy => [96, 168, 164],
        }
    };
    let mut img = RgbImage::new(n as u32, n as u32);
    let plots: Vec<Option<worldgen::settlements::farmland::Plot>> =
        (0..n * n).map(|i| plot(c, seed, x0 + i % n, z0 + i / n)).collect();
    let (mut tilled, mut worked, mut far, mut cells, mut wet) = (0usize, 0usize, 0.0f32, 0usize, 0usize);
    for z in 0..n {
        for x in 0..n {
            let (lx, lz) = (x0 + x, z0 + z);
            let col = sampler.column(lx, lz);
            let here = plots[(z * n + x) as usize];
            // Water standing in a field: a paddy's, or a ditch's.
            if here.is_some() && worldgen::settlements::farmland::paddy::flooded(&col) {
                wet += 1;
            }
            let edge = |dx: i32, dz: i32| {
                let (a, b) = (x + dx, z + dz);
                a < n && b < n && plots[(b * n + a) as usize].map(|p| p.id) != here.map(|p| p.id)
            };
            let color = if col.water_surface().is_some() && !here.is_some_and(|p| p.crop == Crop::Paddy) {
                [40, 90, 170]
            } else if col.cover == Cover::Trail {
                [92, 66, 44]
            } else if c.land.yard(lx, lz) {
                [196, 192, 184]
            } else if let Some(p) = here {
                cells += 1;
                worked += (p.managed >= worldgen::settlements::farmland::influence::PASTURE) as usize;
                tilled += p.crop.tilled() as usize;
                let from = (farm.at.x - lx as f32 - 0.5).hypot(farm.at.y - lz as f32 - 0.5) - farm.radius;
                far = far.max(from);
                if edge(1, 0) || edge(0, 1) { [44, 40, 30] } else { crop_color(p.crop) }
            } else {
                Biome::from_u8(c.biome[((lz as f32 / c.cell_size()) as usize).min(c.size - 1) * c.size + ((lx as f32 / c.cell_size()) as usize).min(c.size - 1)])
                    .map_color()
                    .map(|v| (v as f32 * 0.55) as u8)
            };
            img.put_pixel(x as u32, z as u32, Rgb(color));
        }
    }
    // The land in pieces: columns of a field worked at least as pasture, joined side to
    // side, on a grid of 2 voxels.
    let g = (n / 2) as usize;
    let mut piece = vec![0u32; g * g];
    let mut sizes: Vec<usize> = Vec::new();
    for start in 0..g * g {
        let worked_at = |i: usize| {
            let (x, z) = ((i % g) as i32 * 2, (i / g) as i32 * 2);
            plots[(z * n + x) as usize].is_some_and(|p| p.owner == k && p.managed >= worldgen::settlements::farmland::influence::PASTURE)
        };
        if piece[start] != 0 || !worked_at(start) {
            continue;
        }
        sizes.push(0);
        let id = sizes.len() as u32;
        let mut stack = vec![start];
        piece[start] = id;
        while let Some(i) = stack.pop() {
            *sizes.last_mut().unwrap() += 1;
            let (x, z) = (i % g, i / g);
            for (dx, dz) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                let (a, b) = (x as i32 + dx, z as i32 + dz);
                if a < 0 || b < 0 || a >= g as i32 || b >= g as i32 {
                    continue;
                }
                let j = b as usize * g + a as usize;
                if piece[j] == 0 && worked_at(j) {
                    piece[j] = id;
                    stack.push(j);
                }
            }
        }
    }
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    let total: usize = sizes.iter().sum();
    let m2 = |v: usize| v as f32 * 4.0 * 0.16;
    println!(
        "  farm {k} at {},{}: {:?} {:?} {:?}, {} people, radius {:.0} m, reach {:.0} m: fields {:.0} m2 ({:.0}% ploughed, {:.0}% pasture or better), out to {:.0} m past the houses; worked land in {} pieces, the largest {:.0}% of it, {} of them over 100 m2; {wet} columns of paddy or ditch water",
        s.x,
        s.z,
        s.kind,
        s.age,
        s.region,
        s.people,
        farm.radius / 2.5,
        farm.reach / 2.5,
        cells as f32 * 0.16,
        tilled as f32 * 100.0 / cells.max(1) as f32,
        worked as f32 * 100.0 / cells.max(1) as f32,
        far / 2.5,
        sizes.len(),
        sizes.first().map_or(0.0, |&v| v as f32 * 100.0 / total.max(1) as f32),
        sizes.iter().filter(|&&v| m2(v) > 100.0).count()
    );
    img
}
