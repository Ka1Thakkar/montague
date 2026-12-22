// Draws a planar YUV 4:2:0 frame, letterboxed, converting to RGB on the GPU so
// the CPU never touches pixel colour conversion.

struct Params {
    // Quad scale in clip space, for letterboxing.
    scale: vec2<f32>,
    // Where the picture's centre is, in clip space.
    offset: vec2<f32>,
    // 0 = BT.709, 1 = BT.601.
    matrix: u32,
    // 0 = limited (TV) range, 1 = full range.
    full_range: u32,
};

@group(0) @binding(0) var tex_y: texture_2d<f32>;
@group(0) @binding(1) var tex_u: texture_2d<f32>;
@group(0) @binding(2) var tex_v: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var<uniform> params: Params;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    // Triangle strip covering the quad.
    let corners = array<vec2<f32>, 4>(
        vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0), vec2(1.0, 1.0),
    );
    let p = corners[i];
    var out: VsOut;
    out.pos = vec4(p * params.scale + params.offset, 0.0, 1.0);
    out.uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var y = textureSample(tex_y, samp, in.uv).r;
    var u = textureSample(tex_u, samp, in.uv).r - 0.5;
    var v = textureSample(tex_v, samp, in.uv).r - 0.5;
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
    return vec4(clamp(rgb, vec3(0.0), vec3(1.0)), 1.0);
}
