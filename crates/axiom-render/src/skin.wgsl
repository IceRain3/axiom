// The vertices of a mesh with bones, worked out once for all who draw it.
struct Bound {
    position: vec3<f32>,
    joints_low: u32,
    normal: vec3<f32>,
    joints_high: u32,
    weights: vec4<f32>,
}
@group(0) @binding(0) var<storage, read> bound: array<Bound>;
@group(0) @binding(1) var<storage, read> bones: array<mat4x4<f32>>;
// The vertex buffer: nine words each, position, normal, uv and colour.
// Copies of the mesh lie one after another.
@group(0) @binding(2) var<storage, read_write> vertices: array<f32>;
// Which copies to work out.
struct Job {
    place: u32,
    bones: u32,
    // Where the shapes of a face it has just now begin, and how many.
    mixes: u32,
    shapes: u32,
}
@group(0) @binding(3) var<storage, read> jobs: array<Job>;
// How each vertex goes in each shape, one shape after another.
struct Delta {
    position: vec4<f32>,
    normal: vec4<f32>,
}
@group(0) @binding(4) var<storage, read> deltas: array<Delta>;
struct Mix {
    shape: u32,
    weight: f32,
}
@group(0) @binding(5) var<storage, read> mixes: array<Mix>;

@compute @workgroup_size(64)
fn cs_skin(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.x;
    let count = arrayLength(&bound);
    if at >= count {
        return;
    }
    let job = jobs[id.y];
    var source = bound[at];
    for (var i = 0u; i < job.shapes; i += 1u) {
        let mix = mixes[job.mixes + i];
        let delta = deltas[mix.shape * count + at];
        source.position += delta.position.xyz * mix.weight;
        source.normal += delta.normal.xyz * mix.weight;
    }
    let joints = vec4<u32>(
        source.joints_low & 0xffffu, source.joints_low >> 16u,
        source.joints_high & 0xffffu, source.joints_high >> 16u,
    );
    var position = vec3<f32>(0.0);
    var normal = vec3<f32>(0.0);
    for (var i = 0u; i < 4u; i += 1u) {
        let weight = source.weights[i];
        if weight == 0.0 {
            continue;
        }
        let bone = bones[job.bones + joints[i]];
        position += (bone * vec4<f32>(source.position, 1.0)).xyz * weight;
        // The inverse transposed, for bones that are stretched.
        let x = cross(bone[1].xyz, bone[2].xyz);
        let y = cross(bone[2].xyz, bone[0].xyz);
        let z = cross(bone[0].xyz, bone[1].xyz);
        let size = dot(bone[0].xyz, x);
        normal += (x * source.normal.x + y * source.normal.y + z * source.normal.z) * (weight / size);
    }
    let long = length(normal);
    normal = select(vec3<f32>(0.0, 1.0, 0.0), normal / long, long > 1e-12);
    let place = (job.place * count + at) * 9u;
    vertices[place] = position.x;
    vertices[place + 1u] = position.y;
    vertices[place + 2u] = position.z;
    vertices[place + 3u] = normal.x;
    vertices[place + 4u] = normal.y;
    vertices[place + 5u] = normal.z;
}
