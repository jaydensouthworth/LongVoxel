// A local field of projected area. Index relative to whole metres in
// world space so the interpolation is continuous through grid scrolls.
// The two-cell apron holds all the trilinear taps during the fade.
vec3 densityCell(vec3 p) {
    return p + fract(pc.pos.xyz) + vec3(31.,9.,31.);
}
uint densityIndex(uvec3 ijk) {
    return cp.rig.w + ijk.x + ijk.z*64u + ijk.y*4096u;
}
#ifdef STORE_TRACKS
layout(std430,set=1,binding=3) buffer OpticalArea {uint area[];};
void deposit(uint cell, vec3 f, float weight) {
    vec4 w = mix(vec4(1.-f.x),vec4(f.x),vec4(0,1,0,1))
           * vec4(1.-f.z,1.-f.z,f.z,f.z) * weight;
    uvec4 q = uvec4(w+0.5);
    if(q.x!=0u) atomicAdd(area[cell],q.x);
    if(q.y!=0u) atomicAdd(area[cell+1u],q.y);
    if(q.z!=0u) atomicAdd(area[cell+64u],q.z);
    if(q.w!=0u) atomicAdd(area[cell+65u],q.w);
}
void depositJoint(uint part, Unit u, PartPose joint) {
    vec4 proxy = poses[uint(poses.length())-partCount()+part].rotation;
    if(proxy.w<0.003)return;
    vec3 at;
    if ((u.motion&0x80000000u)==0u) {
        at = rotate(joint.rotation,proxy.xyz)+joint.translation.xyz;
    } else {
        uint k = cp.first + ((u.motion & 0xffffffu)+part)*3u;
        vec4 a = live[k], b=live[k+1u], c=live[k+2u];
        if(dot(a.xyz,a.xyz)<0.0001)return;
        at=mat3(a.xyz,b.xyz,c.xyz)*proxy.xyz+vec3(a.w,b.w,c.w);
    }
    vec3 p=densityCell(u.position+worldTurn(at,unpackSnorm2x16(u.direction))*u.scale);
    if(any(lessThan(p,vec3(0))) || any(greaterThanEqual(p,vec3(63,19,63))))return;
    uint cell=densityIndex(uvec3(p));
    vec3 f=fract(p);
    float weight=4096.*proxy.w*min(4.,u.scale*u.scale);
    deposit(cell,f,(1.-f.y)*weight);
    deposit(cell+4096u,f,f.y*weight);
}
#else
float occupiedLayer(uint cell, vec3 f) {
    return mix(mix(float(sunlight[cell]),float(sunlight[cell+1u]),f.x),
               mix(float(sunlight[cell+64u]),float(sunlight[cell+65u]),f.x),f.z);
}
// Sample above and just outside the receiving surface. The integral
// represents a broad cone of visibility, never a replacement for a
// contact shadow. Fade in world space before the outer cells scroll.
float occupiedSky(vec3 relative, vec3 normal) {
    if(cp.rig.w == 0u) return 0.;
    float edge=max(max(abs(relative.x),abs(relative.z))*(1./28.),abs(relative.y)*(1./7.));
    if(edge>=1.)return 0.;
    vec3 p=densityCell(relative+0.46*normal+0.37*pc.sun.xyz+vec3(0.,0.28,0.));
    uint cell=densityIndex(uvec3(p));
    vec3 f=fract(p);
    float q=mix(occupiedLayer(cell,f),occupiedLayer(cell+4096u,f),f.y)*(1./4096.);
    return max(0.,q-0.07)*(1.-smoothstep(0.70,1.,edge));
}
#endif
