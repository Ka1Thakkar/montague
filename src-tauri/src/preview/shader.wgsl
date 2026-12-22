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
};

@group(0) @binding(0) var tex_y: texture_2d<f32>;
@group(0) @binding(1) var tex_u: texture_2d<f32>;
@group(0) @binding(2) var tex_v: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var<uniform> params: Params;
@group(0) @binding(5) var tex_a: texture_2d<f32>;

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
    let mixed = mix(clamp(rgb, vec3(0.0), vec3(1.0)), params.tint.rgb, params.tint.w);
    return vec4(mixed * a, a);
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
    let edge = select(1.0, inside.x * inside.y, params.soften == 1u);
    return sum / f32(n * n) * params.opacity * edge;
}
