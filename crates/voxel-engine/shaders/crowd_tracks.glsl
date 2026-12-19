// Track addresses wrap inside their own 64-frame bank. A mask
// follows each layer sample so a rig can carry a different action
// above and below a joint without a live pose allocation.
PartPose betweenPoses(PartPose p, PartPose q, float t) {
    vec4 last = dot(p.rotation,q.rotation)<0. ? -q.rotation : q.rotation;
    return PartPose(normalize(mix(p.rotation,last,t)),mix(p.translation,q.translation,t));
}

PartPose trackPose(uint part, float t) {
    uint a = uint(t);
    uint b = (a & ~63u) | ((a+1u)&63u);
    return betweenPoses(poses[a*partCount()+part], poses[b*partCount()+part],fract(t));
}

vec3 rotate(vec4 q, vec3 v) {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

PartPose sampleLayers(uint part, uint motion, uint low) {
    bool layered = (motion & 0x40000000u) != 0u;
    float key = layered ? float(motion&8191u)*(1./16.) : fract(uintBitsToFloat(motion))*64.;
    PartPose p = trackPose(part,key);
    if (layered && ((motion&0x3e000000u)!=0u || low!=0u)) {
        PartPose q=trackPose(part,float((motion>>13u)&4095u)*(1./8.));
        float weight=float((motion>>25u)&31u)*(1./31.);
        p=betweenPoses(p,q,mix(float(low)*(1./15.),weight,q.translation.w));
    }
    return p;
}

PartPose sampleTrack(uint part, Unit u) {
    PartPose p;
    if ((u.motion & 0x40000000u) != 0u && (u.gradient & 128u) != 0u) {
        // The tail in each frame has one vec4 per possible instance.
        uint tail = cp.first + uint(live.length()-units.length())/2u;
        uvec4 pair = floatBitsToUint(live[tail + (u.motion&0x3fffffffu)]);
        p = betweenPoses(sampleLayers(part,pair.x,pair.z&15u),
                         sampleLayers(part,pair.y,pair.z>>4u), uintBitsToFloat(pair.w));
    } else {
        uint low=((u.gradient>>5u)&3u)|((u.gradient>>19u)&12u);
        p=sampleLayers(part,u.motion,low);
    }
    return p;
}

// Sample a shared bone once for colour, shadow and all lighting probes.
// The cache lives in the current frame's part of the lighting arena.
#ifdef STORE_TRACKS
layout(std430, set=1,binding=3) writeonly buffer MotionStore { PartPose rigPose[]; };
#else
layout(std430, set=1,binding=3) readonly buffer MotionStore { PartPose rigPose[]; };
#endif
void animatedPlacement(vec3 position, uint part, Unit u, uint actor, inout vec3 n, out vec3 at) {
    PartPose p;
#ifndef STORE_TRACKS
    uint local = actor-cp.rig.x;
    if (local < cp.rig.y) {
        p = rigPose[cp.rig.z+local*partCount()+part];
    } else
#endif
    {
        p = sampleTrack(part,u);
    }
    at = rotate(p.rotation,position) + p.translation.xyz;
    n = rotate(p.rotation,n);
}
