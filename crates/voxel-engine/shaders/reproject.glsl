// Moving points between last frame's screen and this one's. Requires
// frame.glsl.

vec3 prevRay(vec2 pixelCenter, vec2 res) {
    vec2 uv = pixelCenter / res * 2.0 - 1.0;
    uv.y = -uv.y;
    return normalize(pc.prevForward.xyz
                     + uv.x * pc.params.x * pc.params.y * pc.prevRight.xyz
                     + uv.y * pc.params.x * pc.prevUp.xyz);
}

// Everything here works relative to the cameras. World coordinates are
// hundreds of thousands of voxels in 32-bit floats - good to a few
// hundredths of a voxel - and a point rebuilt from them and projected
// again lands a tenth of a pixel off for anything near: enough that a
// perfectly still image would be resampled, and blurred, every frame. The
// camera's own motion, a difference of two nearby positions, is exact.
vec3 camDelta() {
    return (pc.pos.xyz - pc.prevPos.xyz) / VOXEL_M;
}

// Screen position (pixels) in the previous frame of a point given
// relative to the previous camera (voxels).
bool toPrev(vec3 v, vec2 res, out vec2 pos, out float dist) {
    float fwd = dot(v, pc.prevForward.xyz);
    dist = length(v);
    pos = vec2(0.0);
    if (fwd <= 1e-3) return false;
    vec2 ndc = vec2(dot(v, pc.prevRight.xyz) / (fwd * pc.params.x * pc.params.y),
                    -dot(v, pc.prevUp.xyz) / (fwd * pc.params.x));
    pos = (ndc * 0.5 + 0.5) * res;
    return true;
}

// Screen position (pixels) in the current frame of a point given relative
// to the current camera (voxels).
bool toCur(vec3 v, vec2 res, out vec2 pos) {
    float fwd = dot(v, pc.forward.xyz);
    pos = vec2(0.0);
    if (fwd <= 1e-3) return false;
    vec2 ndc = vec2(dot(v, pc.right.xyz) / (fwd * pc.params.x * pc.params.y),
                    -dot(v, pc.up.xyz) / (fwd * pc.params.x));
    pos = (ndc * 0.5 + 0.5) * res;
    return true;
}
