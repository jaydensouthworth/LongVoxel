// Depth in voxel units for compositing raster geometry over the traced
// image. At an edge the latest ray can hit either side on every jitter
// cycle. At rest, keep occlusion on the nearest surface confirmed within
// the last full cycle. Never drag it across the screen during motion.
layout(binding = 5, r32f) uniform readonly image2D tOut;
layout(binding = 17, r32f) uniform readonly image2D tNear;

float sceneDepth(ivec2 ip, out bool confirmed) {
    confirmed = false;
    if (pc.misc3.y > 0.) {
        float held = imageLoad(tNear, ip).r;
        if ((floatBitsToUint(held) & NEAR_AGE_MASK) < NEAR_HOLD_REST / 2u) {
            confirmed = true;
            return nearDepth(held);
        }
    }
    return imageLoad(tOut, ip).r;
}

float sceneDepth(ivec2 ip) {
    bool confirmed;
    return sceneDepth(ip, confirmed);
}
