#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "body_depth.glsl"
#include "crowd.glsl"
#include "crowd_sun.glsl"
#ifdef NEAR_CAST
#include "crowd_near.glsl"
#endif

layout(location=0) in vec3 position;
layout(location=1) in uint face;

// Share centroid components and flat IDs. Keep all pixel-centre
// derivatives in their own locations for the finish.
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

float exactSun(uint actor, uint batch) {
#ifdef NEAR_RECEIVE
    if (batch!=0u) {
        // Reverse ranks at the end of Views, then one bit per distinct
        // position within this placed part. See RayJobs in formations.rs.
        const uint words = 16384u;
        uint rank = views[views.length()-1-gl_VertexIndex];
        uint base = uint(sunlight.length()) - (actor < uint(units.length())/2u ? 2u*words : words);
        uint mask = sunlight[base+batch+(rank>>5u)];
        return float((mask>>(rank&31u))&1u);
    }
#endif
    return sunVisibility(relative);
}

float unitSun(vec3 center, vec2 extent, uint actor, uint gradient, uint batch) {
    if (pc.sun.y<=0. || (!hasPaint() && dot(normal,pc.sun.xyz)<=0.)) return 0.;
    float size = sunFootprint(center,extent);
    if (size > SUN_GRID) {
#ifdef NEAR_RECEIVE
        // With no space for separate projection samples, the extra
        // clear-cone proof can still save a direct vertex trace.
        vec3 local = (relative-center)/max(sunExtent(extent),vec3(.001))*.5+.5;
        if (!directCaster() && size >= SUN_EXACT + 2.*SUN_GUARD && (gradient&1u)!=0u &&
            all(lessThanEqual(abs(local-.5),vec3(.5)))) {
            uvec3 cell = min(uvec3(local*vec3(2.,8.,2.)),uvec3(1u,7u,1u));
            uint k = cell.x + 2u*cell.z + 4u*cell.y;
            if ((sunlight[actor] & (1u<<k))!=0u) return 1.;
        }
#endif
        float exact = exactSun(actor,batch);
        if (size >= SUN_EXACT) return exact;
        float grid = unitWindowSun(actor,relative,center,extent);
        return mix(grid,exact,smoothstep(SUN_GRID,SUN_EXACT,size));
    }
    return unitWindowSun(actor,relative,center,extent);
}

vec3 rotate(vec4 q, vec3 v) {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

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

void main() {
    // One draw per chosen component. A placement refers back to the
    // figure's shared root, palette and sun samples. Ordinary poses
    // remain three vec4s, with no indirection.
    uint profile = 0xffffffffu;
    uint batch = 0u;
    bool component = cp.phases==0u;
    uint index = uint(gl_InstanceIndex);
    uint offset = cp.first + index*4u;
    vec3 shape = vec3(cp.centerY,cp.extent);
    if (component) {
        vec4 record = live[offset];
        index = floatBitsToUint(record.x);
        shape = record.yzw;
        if ((index & 0x80000000u)!=0u) {
            index &= 0x7fffffffu;
            profile = floatBitsToUint(record.y);
        }
        if (units.length() <= 65536) {
            batch = index>>16u;
            index &= 65535u;
        }
    }
#ifndef NEAR_CAST
    if (hiddenUnit(index)) {
        gl_Position = vec4(0.,0.,-1.,1.);
        return;
    }
#endif
    Unit u = units[index];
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
        float t = fract(uintBitsToFloat(u.motion))*64.;
        uint a = uint(t), b = (a+1u)&63u;
        PartPose p = poses[a*partCount() + part];
        PartPose q = poses[b*partCount() + part];
        vec4 end = dot(p.rotation,q.rotation) < 0. ? -q.rotation : q.rotation;
        vec4 rotation = normalize(mix(p.rotation,end,fract(t)));
        at = rotate(rotation,position) + mix(p.translation.xyz,q.translation.xyz,fract(t));
        n = rotate(rotation,n);
    }
    vec2 heading = unpackSnorm2x16(u.direction);
    shape *= u.scale;
    normal = worldTurn(n, heading);
    relative = u.position + worldTurn(at, heading)*u.scale;
#ifdef NEAR_CAST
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
    coverage = floor(sightCoverage(u.position)*4.+.5) + 8.*float((u.gradient>>16u)&15u);
#ifdef NEAR_RECEIVE
    localPoint = position;
    centrePoint = relative;
    // Four successive corners share one facet. Keep any small
    // difference in dye on that facet as the geometry deforms.
    material |= (uint(gl_VertexIndex)>>2u)<<8u;
    // Surface extraction always emits four successive corners per quad.
    uint i = uint(gl_VertexIndex) & 3u;
    cornerUV = vec2(float(i==1u || i==2u),float(i>=2u));
#endif
#endif
}
