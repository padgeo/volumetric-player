// The picture is drawn exactly as filmed. Lighting comes in milestone 2.
@group(0) @binding(0) var<uniform> camera: mat4x4<f32>;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> Corner {
    return Corner(camera * vec4(position, 1.0), uv);
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4<f32> {
    return vec4(textureSample(picture, smooth_sampler, corner.uv).rgb, 1.0);
}
