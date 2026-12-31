// Draws one layer of the picture: a planar YUV 4:2:0 frame, cropped, sized,
// turned and blended over what is there, converting to RGB on the GPU so the
// CPU never touches pixel colour conversion.

struct Params {
    // Turns the picture's own coordinates (-1 to 1, y up) into clip space:
    // its x axis in xy and its y axis in zw.
    basis: vec4<f32>,
    // The part of the picture drawn: left, top, right, bottom, from 0 to 1.
    part: vec4<f32>,
    // Where the picture's centre is, in clip space.
    offset: vec2<f32>,
    opacity: f32,
    // 0 = BT.709, 1 = BT.601.
    matrix: u32,
    // 0 = limited (TV) range, 1 = full range.
    full_range: u32,
    // 1 to soften the edges, when they cross the pixels at an angle.
    soften: u32,
    // A colour to mix it with, and in w, how much of it.
    tint: vec4<f32>,
    // What red, green and blue are multiplied by, and in w, whether the
    // colours are changed at all besides by the LUT.
    gain: vec4<f32>,
    // Contrast as a slope, then highlights, shadows and saturation.
    tone: vec4<f32>,
    // The colours at the LUT's first place, and in w, how much of it.
    lut_from: vec4<f32>,
    // Those at its last, and in w, its size.
    lut_to: vec4<f32>,
    // Its edge, in parts of the layer's height: half its width and height,
    // how round its corners are, or -1 for a plain rectangle, and how far in
    // a shadow's edge goes.
    edge: vec4<f32>,
    // Where the hole in it has its middle, and the cosine and sine of how
    // that is turned.
    hole_at: vec4<f32>,
    // Half the hole's width and height, how round its corners are, and in w,
    // whether there is one.
    hole: vec4<f32>,
};

@group(0) @binding(0) var tex_y: texture_2d<f32>;
@group(0) @binding(1) var tex_u: texture_2d<f32>;
@group(0) @binding(2) var tex_v: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var<uniform> params: Params;
@group(0) @binding(5) var tex_a: texture_2d<f32>;
@group(1) @binding(0) var tex_lut: texture_3d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Across the part drawn, 0 to 1.
    @location(1) across: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    // Triangle strip covering the part drawn.
    let corners = array<vec2<f32>, 4>(
        vec2(0.0, 1.0), vec2(1.0, 1.0), vec2(0.0, 0.0), vec2(1.0, 0.0),
    );
    var out: VsOut;
    out.across = corners[i];
    out.uv = mix(params.part.xy, params.part.zw, out.across);
    let p = vec2(out.uv.x * 2.0 - 1.0, 1.0 - out.uv.y * 2.0);
    out.pos = vec4(p.x * params.basis.xy + p.y * params.basis.zw + params.offset, 0.0, 1.0);
    return out;
}

// The colour at `uv`, premultiplied by how solid it is.
fn colour(uv: vec2<f32>) -> vec4<f32> {
    var y = textureSampleLevel(tex_y, samp, uv, 0.0).r;
    var u = textureSampleLevel(tex_u, samp, uv, 0.0).r - 0.5;
    var v = textureSampleLevel(tex_v, samp, uv, 0.0).r - 0.5;
    if (params.full_range == 0u) {
        y = (y - 16.0 / 255.0) * (255.0 / 219.0);
        u = u * (255.0 / 224.0);
        v = v * (255.0 / 224.0);
    }
    var rgb: vec3<f32>;
    if (params.matrix == 0u) {
        rgb = vec3(y + 1.5748 * v, y - 0.1873 * u - 0.4681 * v, y + 1.8556 * u);
    } else {
        rgb = vec3(y + 1.402 * v, y - 0.344136 * u - 0.714136 * v, y + 1.772 * u);
    }
    let a = textureSampleLevel(tex_a, samp, uv, 0.0).r;
    return vec4(clamp(rgb, vec3(0.0), vec3(1.0)) * a, a);
}

const LUMA = vec3(0.2126, 0.7152, 0.0722);

// The clip's own change of colour (see grade.rs).
fn grade(rgb: vec3<f32>) -> vec3<f32> {
    var c = rgb;
    if (params.lut_from.w > 0.0) {
        let size = params.lut_to.w;
        let at = clamp((c - params.lut_from.rgb) / (params.lut_to.rgb - params.lut_from.rgb), vec3(0.0), vec3(1.0));
        // From the middle of the first texel to that of the last.
        let to = textureSampleLevel(tex_lut, samp, (at * (size - 1.0) + 0.5) / size, 0.0).rgb;
        c = mix(c, to, params.lut_from.w);
    }
    if (params.gain.w == 0.0) {
        return c;
    }
    c = max((c * params.gain.rgb - 0.5) * params.tone.x + 0.5, vec3(0.0));
    // Bright and dark parts by how bright a pixel is, so its hue stays. The
    // curves never turn back on themselves: brighter stays brighter.
    let y = clamp(dot(c, LUMA), 0.0, 1.0);
    let highlights = params.tone.y * select(1.0, 1.8, params.tone.y < 0.0);
    let shadows = params.tone.z * select(1.0, 1.8, params.tone.z > 0.0);
    let dark = 1.0 - y;
    c *= 1.0 + shadows * dark * dark * dark + highlights * dark * y * y;
    c = mix(vec3(dot(c, LUMA)), c, params.tone.w);
    return clamp(c, vec3(0.0), vec3(1.0));
}

// How far `p` is outside a rectangle with round corners around the origin;
// negative inside it.
fn outside(p: vec2<f32>, half_size: vec2<f32>, corner: f32) -> f32 {
    let r = min(corner, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + r;
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// How much of the layer there is at `across`.
fn edge_at(across: vec2<f32>) -> f32 {
    let p = (across - 0.5) * 2.0 * params.edge.xy;
    // The size of a pixel.
    let px = max(fwidth(p.y) + fwidth(p.x), 1e-6) * 0.5;
    let blur = params.edge.w;
    var much: f32;
    if (blur > 0.0) {
        // The shadow of a shape half as far in as it fades over.
        let d = outside(p, params.edge.xy - blur * 0.5, params.edge.z);
        let t = clamp(0.5 - d / blur, 0.0, 1.0);
        much = t * t * (3.0 - 2.0 * t);
    } else {
        much = clamp(0.5 - outside(p, params.edge.xy, params.edge.z) / px, 0.0, 1.0);
    }
    if (params.hole.w > 0.0) {
        let off = p - params.hole_at.xy;
        let turned = vec2(off.x * params.hole_at.z + off.y * params.hole_at.w, off.y * params.hole_at.z - off.x * params.hole_at.w);
        much *= clamp(0.5 + outside(turned, params.hole.xy, params.hole.z) / px, 0.0, 1.0);
    }
    return much;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // How far apart neighbouring pixels are in the picture. When it is drawn
    // much smaller than it is, one sample would skip pixels and shimmer, so
    // average several across the pixel.
    let dx = dpdx(in.uv);
    let dy = dpdy(in.uv);
    let size = vec2<f32>(textureDimensions(tex_y));
    let step = max(length(dx * size), length(dy * size));
    let n = u32(clamp(ceil(step / 2.0 - 0.01), 1.0, 4.0));
    var sum = vec4(0.0);
    for (var i = 0u; i < n; i++) {
        for (var j = 0u; j < n; j++) {
            let at = (vec2(f32(i), f32(j)) + 0.5) / f32(n) - 0.5;
            sum += colour(in.uv + dx * at.x + dy * at.y);
        }
    }
    // The outermost pixel fades, so turned edges aren't jagged.
    let inside = clamp(min(in.across, 1.0 - in.across) / max(fwidth(in.across), vec2(1e-6)) + 0.5, vec2(0.0), vec2(1.0));
    let shaped = edge_at(in.across);
    let edge = select(select(1.0, inside.x * inside.y, params.soften == 1u), shaped, params.edge.z >= 0.0);
    let drawn = sum / f32(n * n);
    var rgb = drawn.rgb;
    if ((params.gain.w != 0.0 || params.lut_from.w > 0.0) && drawn.a > 0.0) {
        rgb = grade(rgb / drawn.a) * drawn.a;
    }
    rgb = mix(rgb, params.tint.rgb * drawn.a, params.tint.w);
    return vec4(rgb, drawn.a) * params.opacity * edge;
}
