// Reverse Z in the shared D32 attachment. Near is one and empty is
// zero. Keeping the reciprocal avoids cancelling nearly equal values
// when separating surfaces a single voxel apart at large distances.
const float BODY_NEAR = 0.02;
float bodyDepth(float forwardM) {
    return BODY_NEAR / max(forwardM, BODY_NEAR);
}
float bodyForward(float depth) {
    return BODY_NEAR / max(depth, 1e-12);
}
