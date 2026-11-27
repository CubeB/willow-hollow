// Particles: small cubes, lit like terrain unless they glow.

struct VIn {
    // Unit cube vertex and its face normal.
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // Per particle.
    @location(2) pos: vec3<f32>,
    @location(3) yaw: f32,
    @location(4) size: vec3<f32>,
    @location(5) glow: f32,
    @location(6) color: vec4<f32>,
    // Pitch about the cube's own x, then roll about its own z, before the yaw.
    @location(7) tilt: vec2<f32>,
    // How far it has dithered out: 0 whole, 1 gone.
    @location(8) dissolve: f32,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) rel: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) glow: f32,
    @location(4) @interpolate(flat) dissolve: f32,
};

// Roll about z, then pitch about x, then yaw about the vertical.
fn turn(v: vec3<f32>, yaw: f32, tilt: vec2<f32>) -> vec3<f32> {
    let cr = cos(tilt.y);
    let sr = sin(tilt.y);
    let a = vec3<f32>(v.x * cr - v.y * sr, v.x * sr + v.y * cr, v.z);
    let cp = cos(tilt.x);
    let sp = sin(tilt.x);
    let b = vec3<f32>(a.x, a.y * cp - a.z * sp, a.y * sp + a.z * cp);
    let c = cos(yaw);
    let s = sin(yaw);
    return vec3<f32>(b.x * c - b.z * s, b.y, b.x * s + b.z * c);
}

@vertex
fn vs(in: VIn) -> VOut {
    let turned = turn(in.corner * in.size, in.yaw, in.tilt);
    let n = turn(in.normal, in.yaw, in.tilt);
    var out: VOut;
    out.rel = in.pos + turned;
    out.clip = G.view_proj * vec4<f32>(out.rel, 1.0);
    out.normal = n;
    out.color = in.color;
    out.glow = in.glow;
    out.dissolve = in.dissolve;
    return out;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    // Something going breaks up in an ordered 4x4 pattern of pixels, as an old screen
    // dithered: no pop, and no glassy half-way.
    if (in.dissolve > 0.0) {
        let p = vec2<u32>(in.clip.xy) & vec2<u32>(3u);
        var bayer = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
        if ((bayer[p.y * 4u + p.x] + 0.5) / 16.0 < in.dissolve) {
            discard;
        }
    }
    var color: vec3<f32>;
    if (in.glow > 0.0) {
        color = in.color.rgb * in.glow;
    } else {
        let ndl = max(dot(in.normal, G.sun_dir.xyz), 0.0);
        let sun = sun_visibility(in.rel, in.normal);
        // A lantern or a fire lights what stands by it, as it does the ground.
        // And, as the terrain is, by the sky only as far as it reaches indoors and by the
        // fixed fires (field_light).
        let field = field_light(in.rel);
        let light = G.sun_color.rgb * ndl * sun + ambient(in.normal) * sky_share(field.x) + local_lights(in.rel, in.normal) + fire_light(in.rel, field.y, field.x);
        color = in.color.rgb * light;
        // A glow below zero is a gloss, as on a crow's black feathers: a blue-purple
        // shine where the sun glances off, and a little of the sky's at the edges.
        if (in.glow < 0.0) {
            let view = normalize(-in.rel);
            let between = normalize(view + G.sun_dir.xyz);
            let shine = pow(max(dot(in.normal, between), 0.0), 10.0) * ndl * sun;
            let edge = pow(1.0 - max(dot(in.normal, view), 0.0), 3.0);
            color += -in.glow * (G.sun_color.rgb * shine * vec3<f32>(0.022, 0.026, 0.075) + ambient(in.normal) * edge * vec3<f32>(0.01, 0.01, 0.028));
        }
    }
    return vec4<f32>(apply_fog(color, in.rel), in.color.a);
}
