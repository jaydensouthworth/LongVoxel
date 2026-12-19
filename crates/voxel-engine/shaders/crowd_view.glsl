#include "frame.glsl"
#include "body_depth.glsl"
#include "crowd.glsl"
#include "crowd_sun.glsl"

layout(location=0) out vec3 relative;
layout(location=1) out vec2 uv;
layout(location=2) flat out uint imageOffset;
#ifdef CROWD_SHADOW
layout(location=6) out float visibility;
#else
layout(location=6) centroid out float visibility;
#endif
#ifdef CROWD_SHADOW
layout(location=3) flat out vec4 floorPlane;
// How much of the sky the caster has over it where it stands, as its
// own shading has it (crowd_cover.glsl).
layout(location=7) flat out float skyOpen;
#else
layout(location=3) flat out uint style;
layout(location=4) flat out vec2 heading;
layout(location=5) flat out vec3 eye;
#include "crowd_cover.glsl"
#endif

#ifndef CROWD_SHADOW
#include "local_sample.glsl"
layout(location=8) flat out vec3 lampLight;
layout(location=9) flat out vec3 lampFrom;
// The mesh's share, in sixteenths, of a figure that both it and this
// view are drawing (nothing: the view draws it all).
layout(location=10) flat out uint meshShare;

// The lamps in reach of the middle of a figure: what they would give a
// surface facing each of them, and the mean direction to them, shorter
// the more they surround it. One ray a lamp. (The same walk of the tree
// as sampleLocalLights.)
void farLamps(vec3 center) {
    lampLight = vec3(0.);
    lampFrom = vec3(0.);
    vec3 point = pc.pos.xyz + center;
    vec3 sum = vec3(0.);
    float weight = 0.;
    for (uint i = 0u; i < pc.localLights.x;) {
        LightNode node = lamps[i++];
        if (node.a.w == 0.0) {
            if (any(lessThan(point, node.a.xyz)) || any(greaterThan(point, node.b.xyz)))
                i = floatBitsToUint(node.b.w);
            continue;
        }
        vec3 toLight = node.a.xyz - point;
        float d2 = dot(toLight, toLight);
        float radius2 = node.a.w * node.a.w;
        if (d2 >= radius2) continue;
        vec3 dir = toLight * inversesqrt(max(d2, 1e-12));
        float visible = lampVisibility(point / VOXEL_M, toLight, VOXEL_M, false, dir * 0.501);
        vec3 energy = localEnergy(node, d2, radius2, 1., visible);
        float w = dot(energy, vec3(0.2126, 0.7152, 0.0722));
        lampLight += energy;
        sum += dir * w;
        weight += w;
    }
    if (weight > 0.) lampFrom = sum / weight;
}
#endif

void main() {
#ifndef CROWD_SHADOW
    lampLight = vec3(0.);
    lampFrom = vec3(0.);
    if (hiddenUnit(uint(gl_InstanceIndex))) {
        gl_Position = vec4(0.,0.,-1.,1.);
        return;
    }
#endif
    bool cached = hasPaint() && (sunlight[units.length()+gl_InstanceIndex]&ATLAS_SUN)!=0u;
    uint light = cached ? sunlight[gl_InstanceIndex] : 0u;
#ifdef CROWD_SHADOW
    if (cached && light==0u) {
        gl_Position = vec4(0.,0.,-1.,1.);
        return;
    }
#endif
    Unit u = units[gl_InstanceIndex];
    vec3 center = u.position + vec3(0,cp.centerY*u.scale,0);
#ifdef CROWD_SHADOW
    // The distant view of a figure whose mesh is drawn as well: the
    // mesh casts the figure's shadow.
    if ((u.gradient & ((1u<<20u)|1u)) == (1u<<20u)) {
        gl_Position = vec4(0.,0.,-1.,1.);
        return;
    }
    vec3 toward = pc.sun.xyz;
    uint flags = (u.motion & 0xc0000000u)==0x40000000u ? 0x007f00ffu : 1u;
    vec2 slope = unpackSnorm2x16(u.gradient & ~(flags | (31u<<16u)));
    vec3 normal = vec3(-slope.x, 1., -slope.y);
    floorPlane = vec4(normal, -dot(normal,u.position));
    skyOpen = 1.;
    if (hasPaint()) {
        uint cover = sunlight[units.length()+gl_InstanceIndex];
        skyOpen = clamp(float((cover>>5u)&31u)*(1./16.),0.,1.);
    }
#else
    vec3 toward = normalize(-center);
    meshShare = (u.gradient>>16u)&15u;
    style = u.style;
    heading = unpackSnorm2x16(u.direction);
    eye = toward*u.scale; // scales the depth relief as well
#endif
    vec3 right = vec3(toward.z, 0., -toward.x);
    right = dot(right,right) < 1e-10 ? pc.right.xyz : normalize(right);
    vec3 up = cross(toward,right);
    imageOffset = viewOf(u,toward,right);
    vec4 rect = viewRectangle(imageOffset);
    uv = vec2(gl_VertexIndex&1, gl_VertexIndex>>1);
#ifdef CROWD_SHADOW
    float vertexHeight = uv.y;
    // Project a wider patch for the near map. The animated limbs and
    // carried objects can reach beyond the silhouette in the atlas.
    bool live = (u.gradient & 1u) != 0u;
    if (live) imageOffset |= 0x80000000u;
    vec2 extra = live ? vec2(0.38) : rect.zw*(1./32.);
    uv += (uv-0.5)*extra/max(rect.zw,vec2(0.001));
#endif
    vec2 plane = rect.xy + rect.zw * (uv * 2. - 1.);
    relative = center + (right * plane.x + up * plane.y)*u.scale;
#ifdef CROWD_SHADOW
    // Project the posed silhouette down the sun direction. Test the
    // actual terrain receiver in the fragment shader.
    float incidence = dot(normal,toward);
    if (incidence <= 0.05) {
        gl_Position = vec4(-2.,-2.,-2.,1.);
        return;
    }
    // Shadow and character must agree on whether sunlight reaches
    // the caster. Sampling along its height softens a partial obstruction.
    // Test on the caster, not on the floor behind it.
    relative -= toward * (dot(normal,relative-u.position) / incidence);
#else
    sky = skyAt((relative.y-center.y) / (cp.extent.y*u.scale),uint(gl_InstanceIndex));
    float vertexHeight = uv.y;
    if (pc.localLights.x > 0u) farLamps(center);
#endif
    if (cached) {
        visibility = unpackUnorm2x16(light)[uint(vertexHeight)];
    } else {
#ifdef CROWD_SHADOW
        vec2 extent = cp.extent*u.scale;
        float dy = clamp(.8*cp.centerY*u.scale,0.,.90*extent.y);
        // Stay on direct taps in a narrow guard band. A rounded size
        // must never reinterpret a lattice mask as a float.
        bool mesh = hasPaint() && (sunlight[units.length()+gl_InstanceIndex]&0x80000000u)==0u;
        float size = sunFootprint(center,extent);
        if (directCaster() && pc.sun.y>0. && (!mesh || size >= SUN_EXACT+2.*SUN_GUARD)) {
            uint index = uint(gl_InstanceIndex);
            visibility = unpackUnorm2x16(sunlight[priorSunIndex(index)])[uint(vertexHeight)];
        } else if (mesh && size < SUN_EXACT) {
            float y = vertexHeight==0. ? -dy : dy;
            visibility = unitWindowSun(uint(gl_InstanceIndex),center + vec3(0.,y,0.),center,extent);
        } else {
            visibility=0.;
            for (uint i=0u;i<4u;i++)
                visibility+=atlasSunTap(center,extent,dy,4u*uint(vertexHeight)+i);
        }
#else
        visibility = sunVisibility(u.position + vec3(0,casterY(vertexHeight,u.scale),0));
#endif
    }
    gl_Position = projectPoint(relative);
#ifdef CROWD_SHADOW
    // A ray through the centre plane reaches the near side of the
    // receiver slab at fraction (d-0.2)/d of its forward depth. Bias
    // the raster depth to that bound for conservative early rejection.
    float eyeGap=abs(floorPlane.w);
    float ratio=length(vec3(pc.params.x*pc.params.y,pc.params.x,1.));
    gl_Position.z=eyeGap>.21+BODY_NEAR*ratio*length(normal)
        ? BODY_NEAR*(eyeGap+.002)/(eyeGap-.206):gl_Position.w;
#endif
}
