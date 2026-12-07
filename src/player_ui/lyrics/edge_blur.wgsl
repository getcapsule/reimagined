@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

fn blur(uv: vec2<f32>, proximity: f32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(source));
    let radius = 7.0 * smoothstep(0.0, 0.85, proximity);
    let step = radius / (2.0 * size);
    let center = textureSample(source, linear_sampler, uv);
    let weights = array<f32, 5>(1.0, 4.0, 6.0, 4.0, 1.0);
    var color = vec4<f32>(0.0);
    for (var y = 0u; y < 5u; y++) {
        for (var x = 0u; x < 5u; x++) {
            let offset = vec2<f32>(f32(x) - 2.0, f32(y) - 2.0);
            color += textureSample(source, linear_sampler, uv + step * offset) * (weights[x] * weights[y]);
        }
    }
    let side = min(uv.x, 1.0 - uv.x) * size.x;
    return mix(center, color / 256.0, smoothstep(0.0, 7.0, side));
}

@fragment
fn top(input: Vertex) -> @location(0) vec4<f32> {
    return blur(input.uv, 1.0 - input.uv.y);
}

@fragment
fn bottom(input: Vertex) -> @location(0) vec4<f32> {
    return blur(input.uv, input.uv.y);
}
