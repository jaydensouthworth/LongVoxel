#include "svo.glsl"

// Project the actor once per stage. One shared weight keeps the entire
// assembly in step as the lattice yields to per-vertex sun rays.
const float SUN_GRID = 0.96;
const float SUN_EXACT = 1.04;
// Beyond the crossfade, compute may repurpose the lattice word for the
// clear-cone mask. Leave a small interval of unassisted exact rays on
// each side of that switch to tolerate rounding between shader stages.
const float SUN_GUARD = 0.001;

// Detailed actors with room beyond the lattice can also store the two
// ground projection samples.
bool directCaster() {
    return hasPaint() && haveLampLists();
}
float sunFootprint(vec3 center, vec2 extent) {
    float z = dot(center,pc.forward.xyz);
    float limit = hasPaint() ? 440. : 144.;
    return extent.y * pc.params.w / max(z * pc.params.x * limit, 1e-6);
}

vec3 sunExtent(vec2 extent) {
    return vec3(extent.x*0.58,extent.y*0.87,extent.x*0.58);
}

// Exactly the same cell mapping for vertex and compute evaluation.
// The light pass replaces its sun lattice by this proof only once
// the actor has completely crossed into exact ray evaluation.
bool provenClear(uint mask, vec3 relative, vec3 center, vec2 extent) {
    vec3 local = (relative-center)/max(sunExtent(extent),vec3(.001))*.5+.5;
    if (!all(lessThanEqual(abs(local-.5),vec3(.5)))) return false;
    uvec3 cell = min(uvec3(local*vec3(2.,8.,2.)),uvec3(1u,7u,1u));
    uint k = cell.x + 2u*cell.z + 4u*cell.y;
    return (mask & (1u << k))!=0u;
}

float sunVisibility(vec3 relative, vec3 d) {
    // A ray sliding along its own line must keep hitting the same eave.
    // Adding a small offset to an eye 8 km from the origin loses up
    // to half a millimetre and can toggle a grazing hit every frame.
    vec3 eye = pc.pos.xyz / VOXEL_M;
    vec3 whole = floor(eye);
    vec3 p = fract(eye) + relative / VOXEL_M;
    float cap = (pc.tops.x - whole.y - p.y) / max(d.y,0.001);
    if (d.y <= 0. || cap <= 0.75) return 1.;
    return traceOccFrom(ivec3(whole), 0u, pc.misc.y, p, d,
                        max(pc.sun.w,0.004), 0.25, min(cap,4800.), 0.5, true);
}

float sunVisibility(vec3 relative) {
    return sunVisibility(relative,pc.sun.xyz);
}

vec3 previousSun() {
    vec2 q = vec2(pc.prevRight.w,pc.prevForward.w);
    float r = dot(q,q);
    return vec3(2.*q.x, 1.-r, 2.*q.y)/(1.+r);
}

struct SunWindow {
    vec3 across;
    vec3 above;
    vec2 cell;
    vec2 anchor;
};
SunWindow sunWindow(vec3 center, vec2 extent, vec3 d) {
    float reach = length(d.xz);
    vec3 u = reach > 1e-5 ? vec3(d.z,0.,-d.x) / reach : vec3(1.,0.,0.);
    vec3 v = cross(d,u);
    float up = reach + .39*d.y;
    // Move the window by whole cells under a moving character.
    // Carry camera travel on the same axes in renderer/sun_grid.rs.
    // An integral cell count per turn keeps phase continuous on wrap.
    vec2 shape = max(vec2(.02), vec2(0.565*extent.x,0.915*max(extent.y,extent.x*.84)/3.));
    vec2 cells = max(round(64./shape), vec2(1.));
    vec2 stepM = 64.*vec2(1.,up)/cells;
    vec2 anchor = vec2(pc.right.w,pc.forward.w);
    vec2 at = vec2(1.,3.) + fract((anchor+vec2(dot(u,center),dot(v,center)/up))*(cells/64.));
    return SunWindow(u,v,stepM,at);
}

vec3 sampleOrigin(SunWindow w, vec3 center, vec2 extent, uint id, vec3 d) {
    vec2 offset = (vec2(id&3u,id>>2u)-w.anchor)*w.cell;
    vec3 point = w.across*offset.x + w.above*offset.y;
    // Slide each ray along its line through the middle of the figure.
    // Minimise squared distance to the centre in scaled coordinates
    // (the figure is taller than it is wide). Clamp to the body height
    // so the lower rays stay above the pavement.
    float ratio = extent.x*.58/max(extent.y*.90,.001);
    float L = dot(d.xz,d.xz);
    float move = (point.y*d.y*(1.-ratio*ratio)) / max(L+ratio*ratio*d.y*d.y,.001);
    float h = .93*extent.y;
    float y = point.y + move*d.y;
    move += (clamp(y,-h,h)-y)/max(d.y,.15);
    return center + point + move*d;
}

float windowSun(uint mask, vec3 relative, vec3 center, vec2 extent, vec3 d) {
    if (mask==0u || mask==0xffffffffu) return float(mask & 1u);
    SunWindow w = sunWindow(center,extent,d);
    vec2 uv = w.anchor + (relative-center)*mat2x3(w.across,w.above)/w.cell;
    uv = clamp(uv,vec2(0.),vec2(3.,7.));
    uvec2 base = min(uvec2(uv),uvec2(2u,6u));
    uint bits = mask >> (base.x + 4u*base.y);
    vec4 v = vec4((uvec4(bits) >> uvec4(0,1,4,5)) & 1u);
    vec2 t = uv - vec2(base);
    return mix(mix(v.x,v.y,t.x),mix(v.z,v.w,t.x),t.y);
}

#ifndef CROWD_LIGHT
float unitWindowSun(uint actor, vec3 relative, vec3 center, vec2 extent) {
    uint mask = sunlight[actor];
    float now = windowSun(mask,relative,center,extent,pc.sun.xyz);
    if (pc.prevPos.w>0. && hasPaint() && haveLampLists()) {
        uint old = sunlight[priorSunIndex(actor)];
        if (old==mask && (mask==0u || mask==0xffffffffu)) return now;
        float prior = windowSun(old,relative,center,extent,previousSun());
        return mix(now,prior,pc.prevPos.w);
    }
    return now;
}
#endif

float atlasSunTap(vec3 center, vec2 extent, float height, uint lane, vec3 d) {
    if (d.y<=0.) return .25;
    SunWindow w = sunWindow(center,extent,d);
    vec2 at = w.anchor;
    at.y += (lane < 4u ? -height : height) * w.above.y / w.cell.y;
    at = clamp(at, vec2(0.), vec2(3.,7.));
    uvec2 corner = uvec2(lane,lane>>1u)&1u;
    uvec2 base=min(uvec2(at),uvec2(2u,6u));
    uvec2 q=base+corner;
    vec3 p = sampleOrigin(w,center,extent,q.x+4u*q.y,d);
    vec2 f = at-vec2(base);
    vec2 weight = mix(1.-f,f,vec2(corner));
    return weight.x * weight.y * sunVisibility(p,d);
}

float atlasSunTap(vec3 center, vec2 extent, float height, uint lane) {
    float now = atlasSunTap(center,extent,height,lane,pc.sun.xyz);
    if (pc.prevPos.w<=0.) return now;
    return mix(now,atlasSunTap(center,extent,height,lane,previousSun()),pc.prevPos.w);
}
