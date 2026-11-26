// The map's flat parts, drawn over the finished frame: the veil behind the large map,
// the panel the corner map lies on, the marks on both, the player's arrow, the compass.
//
// Everything is one instanced quad per thing drawn. Colours are sRGB, as the target is
// written without encoding. The land itself is a model (relief.wgsl).

struct Uniforms {
    screen: vec2<f32>,
    // The map's middle and half its size, in pixels.
    centre: vec2<f32>,
    half: vec2<f32>,
    // Voxels of the world per pixel of the map.
    voxels_per_px: f32,
    // 1 for a round map, 0 for a rounded square.
    round: f32,
    time: f32,
    corner: f32,
    pad: vec2<f32>,
    // The strip of sky under the clock: its middle and half its size, in pixels.
    strip: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

const VEIL: u32 = 0u;
const GLOW: u32 = 2u;
const ARROW: u32 = 3u;
const CIRCLE: u32 = 4u;
const TRIANGLE: u32 = 5u;
const DIAMOND: u32 = 6u;
const RING: u32 = 7u;
const LINE: u32 = 9u;
const PANEL: u32 = 10u;
const FACE: u32 = 11u;
const HAND: u32 = 12u;
const SKY: u32 = 13u;
const HILLS: u32 = 14u;
const FRAME: u32 = 15u;
// Added to a kind: drawn off the map; kept within the strip of sky.
const FREE: u32 = 16u;
const IN_SKY: u32 = 32u;
// Where the horizon lies in the strip, from -1 at its top to 1 at its foot (clock.rs).
const HORIZON: f32 = 0.35;
const PI: f32 = 3.14159265;

const RIM: vec3<f32> = vec3<f32>(0.95, 0.935, 0.89);
const INK: vec3<f32> = vec3<f32>(0.16, 0.15, 0.14);

struct Instance {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) dir: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) kind: u32,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    // Position within the quad, before turning: -1..1 each way.
    @location(0) q: vec2<f32>,
    @location(1) px: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) kind: u32,
    @location(4) @interpolate(flat) size: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    var corners = array<vec2<f32>, 4>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0), vec2(1.0, 1.0));
    let q = corners[vi];
    let a = q * inst.size;
    let d = inst.dir;
    let px = inst.pos + vec2(a.x * d.x - a.y * d.y, a.x * d.y + a.y * d.x);
    var out: VOut;
    out.clip = vec4(px.x / u.screen.x * 2.0 - 1.0, 1.0 - px.y / u.screen.y * 2.0, 0.0, 1.0);
    out.q = q;
    out.px = px;
    out.color = inst.color;
    out.kind = inst.kind;
    out.size = inst.size;
    return out;
}

// Distance in pixels from the map's edge, negative inside.
fn map_edge(px: vec2<f32>) -> f32 {
    let o = px - u.centre;
    if u.round > 0.5 {
        return length(o) - u.half.x;
    }
    let q = abs(o) - u.half + vec2(u.corner);
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - u.corner;
}

// Distance in pixels from the edge of a box with round ends, `o` from its middle.
fn pill(o: vec2<f32>, half: vec2<f32>) -> f32 {
    let r = min(half.x, half.y);
    let q = abs(o) - half + vec2(r);
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn sd_triangle(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> f32 {
    let e0 = b - a;
    let e1 = c - b;
    let e2 = a - c;
    let v0 = p - a;
    let v1 = p - b;
    let v2 = p - c;
    let pq0 = v0 - e0 * clamp(dot(v0, e0) / dot(e0, e0), 0.0, 1.0);
    let pq1 = v1 - e1 * clamp(dot(v1, e1) / dot(e1, e1), 0.0, 1.0);
    let pq2 = v2 - e2 * clamp(dot(v2, e2) / dot(e2, e2), 0.0, 1.0);
    let s = sign(e0.x * e2.y - e0.y * e2.x);
    let d = min(min(vec2(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x)), vec2(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x))), vec2(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x)));
    return -sqrt(d.x) * sign(d.y);
}

fn over(under: vec4<f32>, top: vec4<f32>) -> vec4<f32> {
    let a = top.a + under.a * (1.0 - top.a);
    if a <= 0.0 {
        return vec4(0.0);
    }
    return vec4((top.rgb * top.a + under.rgb * under.a * (1.0 - top.a)) / a, a);
}

// A filled shape with a thin light outline, from its signed distance in pixels.
fn icon(d: f32, fill: vec4<f32>, outline: vec3<f32>) -> vec4<f32> {
    let inside = clamp(0.5 - d, 0.0, 1.0);
    let rim = clamp(0.5 - (d - 1.3), 0.0, 1.0);
    let c = mix(outline, fill.rgb, inside);
    return vec4(c, rim * fill.a);
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    if in.kind == VEIL {
        return in.color;
    }
    let edge = map_edge(in.px);
    if in.kind == PANEL {
        var col = vec4(0.0);
        if edge < 0.5 {
            col = in.color;
            col.a *= clamp(0.5 - edge, 0.0, 1.0);
        } else {
            // A soft shadow under the map.
            col = vec4(0.0, 0.0, 0.0, 0.22 * exp(-edge / 2.5));
        }
        // The frame: a thin pale line along the edge.
        let ring = clamp(1.0 - abs(edge + 0.4) / 0.9, 0.0, 1.0);
        return over(col, vec4(RIM, 0.9 * ring));
    }
    // Everything else stays on the map, or within the strip of sky, or off the map
    // where it is put.
    var clip = 1.0;
    if (in.kind & IN_SKY) != 0u {
        clip = clamp(0.5 - pill(in.px - u.strip.xy, u.strip.zw), 0.0, 1.0);
    } else if (in.kind & FREE) == 0u {
        clip = clamp(0.5 - (edge + 1.5), 0.0, 1.0);
    }
    if clip <= 0.0 {
        discard;
    }
    let p = in.q * in.size;
    var out = vec4(0.0);
    switch in.kind & 15u {
        case GLOW: {
            let r2 = dot(in.q, in.q);
            let fade = 1.0 - smoothstep(0.7, 1.0, sqrt(r2));
            let glow = exp(-r2 * 4.0) * fade;
            let core = exp(-r2 * 30.0);
            out = vec4(mix(in.color.rgb, vec3(1.0), core * 0.5), in.color.a * (glow * 0.8 + core * 0.4));
        }
        case ARROW: {
            let s = in.size.x;
            let body = sd_triangle(p, vec2(s, 0.0), vec2(-0.75 * s, 0.68 * s), vec2(-0.75 * s, -0.68 * s));
            let notch = sd_triangle(p, vec2(-0.3 * s, 0.0), vec2(-1.2 * s, 1.0 * s), vec2(-1.2 * s, -1.0 * s));
            let d = max(body, -notch) + 0.5;
            let inside = clamp(0.5 - d, 0.0, 1.0);
            let rim = clamp(0.5 - (d - 1.4), 0.0, 1.0);
            out = vec4(mix(INK, in.color.rgb, inside), rim * in.color.a);
        }
        case CIRCLE: {
            out = icon(length(p) - in.size.x * 0.62, in.color, RIM);
        }
        case TRIANGLE: {
            let s = in.size.x * 0.8;
            out = icon(sd_triangle(p, vec2(0.0, -s), vec2(s, 0.75 * s), vec2(-s, 0.75 * s)), in.color, RIM);
        }
        case DIAMOND: {
            out = icon((abs(p.x) + abs(p.y)) * 0.7071 - in.size.x * 0.5, in.color, RIM);
        }
        case RING: {
            let r = length(p);
            out = icon(max(r - in.size.x * 0.68, in.size.x * 0.28 - r), in.color, RIM);
        }
        case LINE: {
            let b = abs(p) - in.size + vec2(1.0);
            let d = length(max(b, vec2(0.0))) + min(max(b.x, b.y), 0.0);
            out = vec4(in.color.rgb, in.color.a * clamp(0.5 - d, 0.0, 1.0));
        }
        case FACE: {
            // A round face as dark as the map's panel, rimmed as it is, with a dot at
            // each hour and bigger ones at the quarters.
            let r = in.size.x / 1.3;
            let d = length(p) - r;
            let a = atan2(p.x, -p.y);
            let k = round(a / (PI / 6.0));
            let tick = vec2(sin(k * PI / 6.0), -cos(k * PI / 6.0)) * r * 0.74;
            let quarter = abs(k - 3.0 * round(k / 3.0)) < 0.5;
            let spot = length(p - tick) - select(0.045, 0.085, quarter) * r;
            let face = mix(in.color.rgb, RIM, clamp(0.5 - spot, 0.0, 1.0) * 0.85);
            let shadow = vec4(0.0, 0.0, 0.0, 0.26 * exp(-max(d, 0.0) / 2.5));
            out = over(shadow, vec4(face, in.color.a * clamp(0.5 - d, 0.0, 1.0)));
            out = over(out, vec4(RIM, 0.9 * clamp(1.0 - abs(d + 0.6) / 0.9, 0.0, 1.0)));
        }
        case HAND: {
            let h = max(in.size.x - in.size.y, 0.0);
            let d = length(vec2(p.x - clamp(p.x, -h, h), p.y)) - in.size.y;
            out = vec4(in.color.rgb, in.color.a * clamp(0.5 - d, 0.0, 1.0));
        }
        case SKY: {
            // Paler toward the horizon, with a soft shadow under it as the map has.
            let o = in.px - u.strip.xy;
            let d = pill(o, u.strip.zw);
            let t = clamp((o.y / u.strip.w + 1.0) / (1.0 + HORIZON), 0.0, 1.0);
            let air = mix(in.color.rgb, mix(in.color.rgb, vec3(1.0, 0.96, 0.9), 0.38), t * t);
            let shadow = vec4(0.0, 0.0, 0.0, 0.22 * exp(-max(d, 0.0) / 2.5));
            out = over(shadow, vec4(air, in.color.a * clamp(0.5 - d, 0.0, 1.0)));
        }
        case HILLS: {
            // Two rows of low hills along the foot, the far row paler.
            let o = (in.px - u.strip.xy) / u.strip.zw;
            let near = HORIZON - 0.07 - 0.09 * sin(o.x * 4.3 + 0.7) - 0.05 * sin(o.x * 9.1 + 2.1);
            let far = HORIZON - 0.2 - 0.1 * sin(o.x * 2.6 + 2.4) - 0.04 * sin(o.x * 7.3);
            let a_near = clamp(0.5 + (o.y - near) * u.strip.w, 0.0, 1.0);
            let a_far = clamp(0.5 + (o.y - far) * u.strip.w, 0.0, 1.0);
            out = over(vec4(mix(in.color.rgb, vec3(0.7, 0.74, 0.8), 0.28), a_far * in.color.a), vec4(in.color.rgb, a_near * in.color.a));
        }
        case FRAME: {
            let d = pill(in.px - u.strip.xy, u.strip.zw);
            out = vec4(RIM, 0.9 * clamp(1.0 - abs(d + 0.4) / 0.9, 0.0, 1.0));
        }
        default: {
            discard;
        }
    }
    out.a *= clip;
    return out;
}
