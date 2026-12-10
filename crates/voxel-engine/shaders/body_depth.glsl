// Depth among the bodies: 1 - BODY_NEAR / (metres along the eye's
// forward): what a triangle's own depth is, drawn with the eye's plane
// that near (body.vert), and what a fragment writes for what it found
// (body.frag). And back, for whoever reads the depths the bodies left
// (gas.frag).
const float BODY_NEAR = 0.02;
float bodyDepth(float forwardM) {
    return 1.0 - BODY_NEAR / max(forwardM, BODY_NEAR);
}
float bodyForward(float depth) {
    return BODY_NEAR / max(1.0 - depth, 1e-9);
}
