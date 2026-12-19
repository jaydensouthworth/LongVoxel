#version 460
#extension GL_GOOGLE_include_directive : enable
#if defined(COMPACT_RECEIVE) && !defined(COMPACT_BASE)
#define NEAR_RECEIVE
#endif
#ifdef COMPACT_BASE
#define COMPACT_RECEIVE
#endif
#include "frame.glsl"
#include "body_depth.glsl"
#include "crowd.glsl"
#define LIGHTING_TRACE
#include "crowd_sun.glsl"
#undef LIGHTING_TRACE
#ifdef NEAR_CAST
#include "crowd_near.glsl"
#endif

#ifdef COMPACT_RECEIVE
layout(std430,set=1,binding=2) readonly buffer Geometry {uvec4 src[];};
uint vertexID;
#else
layout(location=0) in vec3 position;
layout(location=1) in uint face;
#define vertexID gl_VertexIndex
#endif

// Share centroid components and flat IDs. Keep all pixel-centre
// derivatives in their own locations for the finish.
#ifdef VISIBILITY
layout(location=3) flat out uint keyBase;
#endif
layout(location=0) centroid out vec3 relative;
layout(location=1) centroid out vec3 normal;
layout(location=2) flat out uint material;
layout(location=2,component=1) flat out uint style;
layout(location=1,component=3) centroid out float occlusion;
layout(location=5) flat out float coverage;
layout(location=2,component=2) flat out uint actorIndex;
layout(location=11) centroid out vec3 lampUV;
layout(location=0,component=3) centroid out float visibility;
#include "crowd_cover.glsl"
#ifdef NEAR_RECEIVE
layout(location=8) out vec3 localPoint;
layout(location=9) out vec2 cornerUV;
layout(location=12) out vec3 centrePoint;
#endif
#include "crowd_pose.glsl"

#include "crowd_tracks.glsl"

float exactSun(uint actor, uint batch) {
#ifdef NEAR_RECEIVE
    if (batch!=0u) {
        // Reverse ranks at the end of Views, then one bit per distinct
        // position within this placed part. See RayJobs in formations.rs.
        const uint words = 65536u;
        uint rank = views[views.length()-1-vertexID];
        uint base = uint(sunlight.length()) - (actor < uint(units.length())/2u ? 2u*words : words);
        uint mask = sunlight[base+batch+(rank>>5u)];
        return float((mask>>(rank&31u))&1u);
    }
#endif
#ifndef WINDOW_ONLY
    uint local = actor - cp.corners.x;
    if (local < cp.corners.y) {
        uint rank = views[views.length()-1-vertexID];
        uint mask = sunlight[cp.corners.z+local*cp.corners.w+(rank>>5u)];
        return float((mask>>(rank&31u))&1u);
    }
#endif
    return sunVisibility(relative);
}

float unitSun(vec3 center, vec2 extent, uint actor, uint gradient, uint batch) {
    if (pc.sun.y<=0. || (!hasPaint() && dot(normal,pc.sun.xyz)<=0.)) return 0.;
#ifndef WINDOW_ONLY
    if (cp.corners.z==0xffffffffu) {
        if (!hasPaint()) return sunVisibility(relative);
        vec2 poles = unpackUnorm2x16(sunlight[actor]);
        float span = max(0.001,cp.centerY*units[actor].scale);
        return mix(poles.x,poles.y,clamp(.5+(relative.y-center.y)/(1.6*span),0.,1.));
    }
    float size = sunFootprint(center,extent);
    if (size > SUN_GRID) {
        // The grid doubles as a clear-sky proof once the actor is
        // fully on per-vertex rays.
        if (size >= SUN_EXACT + 2.*SUN_GUARD && batch == 0u &&
            provenClear(sunlight[actor],relative,center,extent)) return 1.;
        float exact = exactSun(actor,batch);
        if (size >= SUN_EXACT) return exact;
        float grid = unitWindowSun(actor,relative,center,extent);
        return mix(grid,exact,smoothstep(SUN_GRID,SUN_EXACT,size));
    }
#endif
    return unitWindowSun(actor,relative,center,extent);
}

#include "crowd_sight.glsl"
void main() {
    // One draw per chosen component. A placement refers back to the
    // figure's shared root, palette and sun samples. Ordinary poses
    // remain three vec4s, with no indirection.
    uint profile = 0xffffffffu;
    uint batch = 0u;
#ifdef WINDOW_ONLY
    const bool component = false;
#else
    bool component = cp.phases==0u;
#endif
#ifdef COMPACT_RECEIVE
    uint key=sunlight[uint(gl_VertexIndex)>>2u];
    uint index=cp.work.x+(key>>16u);
    vertexID=views[cp.list.y+6u*(key&65535u)]+(uint(gl_VertexIndex)&3u);
    uvec4 packed=src[cp.list.z+vertexID];
    vec3 position=uintBitsToFloat(packed.xyz);
    uint face=packed.w;
#else
    uint index = uint(gl_InstanceIndex);
#endif
    uint offset = cp.first + index*4u;
    vec3 shape = vec3(cp.centerY,cp.extent);
    if (component) {
        vec4 record = live[offset];
        index = floatBitsToUint(record.x);
        shape = vec3(record.y,abs(record.zw));
        if ((index & 0x80000000u)!=0u) {
            index &= 0x7fffffffu;
            profile = floatBitsToUint(record.y);
        }
        if (units.length() <= 131072) {
            uvec2 high = floatBitsToUint(record.zw)>>31u;
            batch = (index>>17u) | (high.x<<14u) | (high.y<<15u);
            index &= 131071u;
        }
    }
#ifndef NEAR_CAST
    if (hiddenUnit(index)) {
        gl_Position = vec4(0.,0.,-1.,1.);
        return;
    }
#endif
    Unit u = units[index];
#ifdef NEAR_CAST
    if (component && (u.gradient & (1u<<20u)) != 0u) {
        gl_Position = vec4(0.,0.,-1.,1.);
        return;
    }
#endif
    uint part = (face>>16u)&255u;
    vec3 at;
    // Decode once in cyclic order. Rotate by swizzling whole vectors,
    // avoiding three dynamically indexed writes for each normal.
    vec3 n = vec3((face & 256u)!=0u ? 1. : -1., 0., 0.);
    if ((face>>24u)!=0u) {
        // (sevenths: see `sculpt` in crowd/surface.rs)
        vec2 uv = vec2(bitfieldExtract(int(face),24,4),bitfieldExtract(int(face),28,4)) / 7.;
        n = vec3(n.x * sqrt(max(0.,1.-dot(uv,uv))), uv);
    }
    uint axis = (face>>9u)&3u;
    n = axis==0u ? n : (axis==1u ? n.zxy : n.yzx);
    if (component || (u.motion & 0x80000000u) != 0u) {
        livePlacement(position,offset,profile,component,part,u,shape,n,at);
    } else {
        animatedPlacement(position,part,u,index,n,at);
    }
    vec2 heading = unpackSnorm2x16(u.direction);
    shape *= u.scale;
    normal = worldTurn(n, heading);
    relative = u.position + worldTurn(at, heading)*u.scale;
#ifdef VISIBILITY
    keyBase=cp.work.z*32u+(uint(gl_InstanceIndex)-cp.work.x)*cp.list.x;
    gl_Position=projectPoint(relative);
#elif defined(NEAR_CAST)
    gl_Position = vec4(nearProject(relative,sunAxes()),1.);
#else
    // Ease out as details become smaller than a pixel. The distant
    // depth image stores the average silhouette without corner terms.
    float projected = max(shape.y,shape.z)*cp.target.y/pc.params.x;
    float depth = dot(relative,pc.forward.xyz);
    float fade = 1. - smoothstep(projected/128.,projected/38.,depth);
    occlusion = float((face>>11u)&31u)*(0.72/31.)*fade;
    actorIndex = index;
    visibility = unitSun(u.position+vec3(0.,shape.x,0.),shape.yz,index,u.gradient,batch);
    if (pc.localLights.x>0u) {
        float freq = lampFrequency(shape.y);
        lampUV.xz = (relative.xz-u.position.xz)*freq + lampAnchor(pc.pos.xz+u.position.xz,freq);
        lampUV.y = (relative.y-u.position.y-shape.x)/max(shape.z*LAMP_HEIGHT,.001)+1.;
    }
    sky = skyAt((relative.y-u.position.y-shape.x) / shape.z,index);
    gl_Position = projectPoint(relative);
    material = face&255u;
    style = u.style;
    // Whole quarters of the sight fade, and above them the mesh's share
    // of a figure that is changing over to its distant view, in
    // sixteenths (crowd.frag takes them apart again).
    uint share = (u.gradient>>16u)&15u;
#ifdef NEAR_RECEIVE
    if (component) share |= (u.gradient>>16u)&16u;
#else
    // The coarse side of a mesh pair reads the same unit as the
    // refined draw. It covers the complementary MSAA samples.
    share |= (u.gradient>>16u)&16u;
#endif
    coverage = floor(sightCoverage(u.position)*4.+.5) + 8.*float(share) + float(lensMask());
#ifdef NEAR_RECEIVE
    localPoint = position;
    centrePoint = relative;
    // The first bind-space corner provokes both triangles. Key its
    // fleck of dye to the fabric itself: repacking the mesh, removing
    // a buried face, or changing another panel must never repaint it.
    uvec3 cell=uvec3(ivec3(round(position*1000.)));
    uint patchKey=cell.x*257u + cell.y*65537u + cell.z*127u;
    material |= patchKey<<8u;
    // Surface extraction always emits four successive corners per quad.
    uint i = uint(vertexID) & 3u;
    cornerUV = vec2(float(i==1u || i==2u),float(i>=2u));
#endif
#endif
}
