// Per-frame parameters shared by every pass (mirrors types.rs FrameParams).

layout(std140, binding = 12) uniform Frame {
    vec4 pos;         // camera position (meters)
    vec4 right;
    vec4 up;
    vec4 forward;
    vec4 prevPos;     // previous frame's camera
    vec4 prevRight;
    vec4 prevUp;
    vec4 prevForward;
    vec4 params;      // x = tan(fovy/2), y = aspect, z = width, w = height
    vec4 misc;        // x = frame index, y = near root size (voxels), z = lod bias, w = debug mode
    vec4 misc2;       // x = beam grid width, y = beam grid height (0 = off), z = parity, w = checkerboard
    vec4 misc3;       // far tree: x = root index (bits), y = near-origin offset (far units), z = far/near scale, w = enabled
    vec4 sun;         // xyz = direction to the sun, w = angular radius (rad)
    vec4 sunColor;    // rgb = sun irradiance at the surface, w = exposure
    vec4 atmo;        // x = haze extinction at 800 m (1/m), y = haze scale height (m), z = sun irradiance above the atmosphere, w = unused
    vec4 ambUp;       // sky irradiance on an up-facing surface
    vec4 ambSide;     // ... on a vertical surface
    vec4 ambDown;     // ... on a down-facing surface (ground bounce)
    vec4 light;       // x = cache stamp, y = request queue capacity, z = samples to converge, w = temporal start enabled
    vec4 light2;      // x = refinement samples per frame (budget), y = camera exactly at rest
    vec4 tops;        // x = top of near content (voxels), y = top of far content (far units), z = camera travel since last frame (voxels), w = distance from the camera to the nearest content (voxels)
} pc;

const float VOXEL_M = 0.0625;

vec3 cameraRay(vec2 uv) {
    return normalize(
        pc.forward.xyz
        + uv.x * pc.params.x * pc.params.y * pc.right.xyz
        + uv.y * pc.params.x * pc.up.xyz);
}

// Sub-pixel jitter (Halton 2,3) used by the temporal accumulation.
vec2 frameJitter() {
    // in checkerboard mode a pixel is traced every other frame: advance the
    // phase every two frames so each pixel still sees all eight offsets
    uint f = uint(pc.misc.x);
    uint fi = (pc.misc2.w > 0.5 ? f >> 1 : f) & 7u;
    const vec2 HALTON[8] = vec2[8](
        vec2(0.500, 0.333), vec2(0.250, 0.667), vec2(0.750, 0.111),
        vec2(0.125, 0.444), vec2(0.625, 0.778), vec2(0.375, 0.222),
        vec2(0.875, 0.556), vec2(0.0625, 0.889));
    return (HALTON[fi] - 0.5) * 0.7;
}

// View ray through a pixel, including this frame's jitter.
vec3 pixelRay(uvec2 pix) {
    vec2 res = pc.params.zw;
    vec2 uv = (vec2(pix) + 0.5 + frameJitter()) / res * 2.0 - 1.0;
    uv.y = -uv.y;
    return cameraRay(uv);
}

// Checkerboard: invocation column -> pixel column for this frame's parity.
uvec2 tracedPixel(uvec2 gid) {
    if (pc.misc2.w > 0.5) {
        uint parity = uint(pc.misc2.z) & 1u;
        gid.x = gid.x * 2u + ((parity + gid.y) & 1u);
    }
    return gid;
}

uint pcgHash(uint v) {
    v = v * 747796405u + 2891336453u;
    v = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (v >> 22u) ^ v;
}

float rand01(inout uint state) {
    state = pcgHash(state);
    return float(state >> 8) * (1.0 / 16777216.0);
}

// Octahedral unit-vector packing, 16+16 bits.
uint packNormal(vec3 n) {
    n /= (abs(n.x) + abs(n.y) + abs(n.z));
    vec2 e = n.z >= 0.0 ? n.xy : (1.0 - abs(n.yx)) * vec2(n.x >= 0.0 ? 1.0 : -1.0,
                                                           n.y >= 0.0 ? 1.0 : -1.0);
    uvec2 q = uvec2(clamp(e * 0.5 + 0.5, 0.0, 1.0) * 65535.0 + 0.5);
    return q.x | (q.y << 16);
}

vec3 unpackNormal(uint p) {
    vec2 e = vec2(float(p & 0xFFFFu), float(p >> 16)) * (2.0 / 65535.0) - 1.0;
    vec3 n = vec3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = max(-n.z, 0.0);
    n.x += n.x >= 0.0 ? -t : t;
    n.y += n.y >= 0.0 ? -t : t;
    return normalize(n);
}

// Sticky near-depth history: a depth with its age (frames since a ray last
// confirmed it) in the low five bits.
const uint NEAR_AGE_MASK = 31u;
// frames a near depth is kept without confirmation: a full jitter cycle
// (8 phases x 2 checkerboard parities) and some slack
const uint NEAR_HOLD = 20u;

float nearDepth(float stored) {
    return uintBitsToFloat(floatBitsToUint(stored) & ~NEAR_AGE_MASK);
}
