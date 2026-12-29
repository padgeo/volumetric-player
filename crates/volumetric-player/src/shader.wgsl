struct Scene {
    camera: mat4x4<f32>,
    eye: vec3<f32>,
    // 1 to light the clip, 0 to show the picture exactly as it is.
    lit: f32,
}

@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) world: vec3<f32>,
}

@vertex
fn vertex(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) normal: vec3<f32>) -> Corner {
    return Corner(scene.camera * vec4(position, 1.0), uv, normal, position);
}

@fragment
fn fragment(corner: Corner, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let colour = textureSample(picture, smooth_sampler, corner.uv).rgb;
    let n = normalize(corner.normal) * select(-1.0, 1.0, front);
    let to_eye = normalize(scene.eye - corner.world);

    // A bright lamp above, a dim one behind, and light from the sky and the ground.
    let key = normalize(vec3(0.5, 0.8, 0.65));
    let back = normalize(vec3(-0.6, 0.25, -0.75));
    let around = mix(vec3(0.20, 0.17, 0.16), vec3(0.42, 0.46, 0.52), n.y * 0.5 + 0.5);
    let light = around + vec3(1.0, 0.96, 0.9) * max(dot(n, key), 0.0) + vec3(0.30, 0.34, 0.42) * max(dot(n, back), 0.0);
    let shine = 0.22 * pow(max(dot(n, normalize(key + to_eye)), 0.0), 60.0)
        + 0.10 * pow(1.0 - max(dot(n, to_eye), 0.0), 4.0);

    // Light adds up in linear colour, so convert there and back.
    let lit = pow(pow(colour, vec3(2.2)) * light + shine, vec3(1.0 / 2.2));
    return vec4(select(colour, lit, scene.lit > 0.5), 1.0);
}
