// A short upright span at the actor's root, independent of pose and
// mesh extents. A riding coat and its satchel fade by exactly the same
// amount. Preserve the subject itself and its immediate surroundings.
float sightCoverage(vec3 root) {
    if (cp.sight.w<=0.) return 1.;
    vec3 aim = cp.sight.xyz + vec3(0,cp.sightHeight,0);
    float along = dot(root.xz,aim.xz);
    float end = dot(aim.xz,aim.xz);
    if (along<=0. || along>=end) return 1.;
    float t = along/end;
    vec3 delta = root - t*aim;
    float side = length(delta.xz);
    float rise = max(0.,abs(delta.y+cp.sightHeight)-0.48);
    float d = length(vec2(side,rise));
    float overlap = 1.-smoothstep(0.27*cp.sight.w,cp.sight.w,d);
    return 1.-overlap*smoothstep(0.,0.29,(1.-t)*sqrt(end));
}
